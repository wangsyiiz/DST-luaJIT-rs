//! API Token 管理 + `/git/...` 鉴权。
//!
//! 只存 token 的 SHA-256（hex），明文只在创建时返回一次。数据落在
//! `serve.sqlite3` 的 `api_tokens` 表。

use std::fs::File;
use std::io::Read;
use std::path::Path;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode, header};
use rusqlite::TransactionBehavior;
use serde_json::{Value, json};

use crate::serve::db;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;
use crate::util::sha256_bytes;

const MAX_TOKEN_NAME_CHARS: usize = 64;
/// last_used_at 写盘节流（Unix 秒；原 1000ms 在秒精度下等价于 1s）。
const TOUCH_INTERVAL_SECS: i64 = 1;

pub enum AuthResult {
    Authenticated { user: String },
    Unauthorized,
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn random_bytes(count: usize) -> Result<Vec<u8>, ApiError> {
    let mut file = File::open("/dev/urandom")
        .map_err(|error| ApiError::internal(format!("无法打开 /dev/urandom: {error}")))?;
    let mut bytes = vec![0u8; count];
    file.read_exact(&mut bytes)
        .map_err(|error| ApiError::internal(format!("读取 /dev/urandom 失败: {error}")))?;
    Ok(bytes)
}

fn validate_name(raw: &str) -> Result<String, ApiError> {
    if raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
        return Err(ApiError::bad_request("name 不能包含 NUL 或换行"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("name 不能为空"));
    }
    if trimmed.chars().count() > MAX_TOKEN_NAME_CHARS {
        return Err(ApiError::bad_request(format!(
            "name 长度不能超过 {MAX_TOKEN_NAME_CHARS} 个字符"
        )));
    }
    Ok(trimmed.to_string())
}

pub fn list(dir: &Path) -> Result<Value, ApiError> {
    let conn = db::connect(dir)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, created_at, last_used_at
             FROM api_tokens
             ORDER BY created_at DESC, rowid DESC",
        )
        .map_err(db::sqlite_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "created_at": row.get::<_, i64>(2)?,
                "last_used_at": row.get::<_, Option<i64>>(3)?,
            }))
        })
        .map_err(db::sqlite_err)?;
    let mut tokens = Vec::new();
    for row in rows {
        tokens.push(row.map_err(db::sqlite_err)?);
    }
    Ok(json!({ "tokens": tokens }))
}

pub fn create(dir: &Path, raw_name: &str) -> Result<Value, ApiError> {
    let name = validate_name(raw_name)?;
    let mut token_bytes = [0u8; 32];
    token_bytes.copy_from_slice(&random_bytes(32)?);
    let token = format!("dst_{}", hex_encode(&token_bytes));
    let hash = sha256_bytes(token.as_bytes());

    let mut conn = db::connect(dir)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db::sqlite_err)?;
    let duplicate: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM api_tokens WHERE name = ?1",
            [&name],
            |row| row.get(0),
        )
        .ok();
    if duplicate.is_some() {
        return Err(ApiError::conflict(format!("token 名称已存在: {name}")));
    }
    let max_created: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(created_at), 0) FROM api_tokens",
            [],
            |row| row.get(0),
        )
        .map_err(db::sqlite_err)?;
    let created_at = db::now_secs().max(max_created.saturating_add(1));

    let mut id = String::new();
    for _ in 0..16 {
        let candidate = format!("tok_{}", hex_encode(&random_bytes(8)?));
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM api_tokens WHERE id = ?1",
                [&candidate],
                |row| row.get(0),
            )
            .ok();
        if exists.is_none() {
            id = candidate;
            break;
        }
    }
    if id.is_empty() {
        return Err(ApiError::internal("无法生成唯一 token id"));
    }
    tx.execute(
        "INSERT INTO api_tokens(id, name, hash, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?4, NULL)",
        rusqlite::params![id, name, hash, created_at],
    )
    .map_err(db::sqlite_err)?;
    tx.commit().map_err(db::sqlite_err)?;
    Ok(json!({
        "id": id,
        "name": name,
        "token": token,
        "created_at": created_at,
    }))
}

pub fn delete(dir: &Path, id: &str) -> Result<Value, ApiError> {
    let conn = db::connect(dir)?;
    let removed = conn
        .execute("DELETE FROM api_tokens WHERE id = ?1", [id])
        .map_err(db::sqlite_err)?;
    if removed == 0 {
        return Err(ApiError::not_found(format!("token 不存在: {id}")));
    }
    Ok(json!({ "ok": true }))
}

pub fn verify_candidate(dir: &Path, candidate: &str) -> Result<bool, ApiError> {
    if candidate.is_empty() {
        return Ok(false);
    }
    let hash = sha256_bytes(candidate.as_bytes());
    let conn = db::connect(dir)?;
    let found = conn
        .query_row(
            "SELECT id, last_used_at FROM api_tokens WHERE hash = ?1",
            [&hash],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .ok();
    let Some((id, last_used_at)) = found else {
        return Ok(false);
    };
    let now = db::now_secs();
    let should_touch = last_used_at.is_none_or(|last| now.saturating_sub(last) >= TOUCH_INTERVAL_SECS);
    if should_touch {
        let _ = conn.execute(
            "UPDATE api_tokens SET last_used_at = ?1 WHERE id = ?2",
            rusqlite::params![now, id],
        );
    }
    Ok(true)
}

/// 解析 `Authorization`：支持 `Basic <base64>`（user:password，user 或 password
/// 等于有效 token）与 `Bearer <token>`。
pub fn authenticate(dir: &Path, headers: &HeaderMap) -> Result<AuthResult, ApiError> {
    let Some(header_value) = headers.get(header::AUTHORIZATION) else {
        return Ok(AuthResult::Unauthorized);
    };
    let Ok(raw) = header_value.to_str() else {
        return Ok(AuthResult::Unauthorized);
    };
    let raw = raw.trim();
    let Some((scheme, credentials)) = raw.split_once(' ') else {
        return Ok(AuthResult::Unauthorized);
    };
    let credentials = credentials.trim();
    if scheme.eq_ignore_ascii_case("bearer") {
        if verify_candidate(dir, credentials)? {
            return Ok(AuthResult::Authenticated {
                user: "token".to_string(),
            });
        }
        return Ok(AuthResult::Unauthorized);
    }
    if scheme.eq_ignore_ascii_case("basic") {
        let Some(decoded) = decode_base64(credentials) else {
            return Ok(AuthResult::Unauthorized);
        };
        let Ok(text) = String::from_utf8(decoded) else {
            return Ok(AuthResult::Unauthorized);
        };
        let Some((user, password)) = text.split_once(':') else {
            return Ok(AuthResult::Unauthorized);
        };
        if verify_candidate(dir, password)?
            || (!user.is_empty()
                && user != password
                && verify_candidate(dir, user)?)
        {
            let resolved_user = if user.is_empty() { "token" } else { user };
            return Ok(AuthResult::Authenticated {
                user: resolved_user.to_string(),
            });
        }
        return Ok(AuthResult::Unauthorized);
    }
    Ok(AuthResult::Unauthorized)
}

pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    let mut padding = 0usize;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    if padding > 2 {
        return None;
    }
    Some(out)
}

pub async fn list_handler(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(list(&state.dir)?))
}

pub async fn create_handler(
    State(state): State<AppState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(body) = payload
        .map_err(|rejection| ApiError::bad_request(format!("请求体不是合法 JSON: {rejection}")))?;
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("缺少 name（字符串）"))?;
    let created = create(&state.dir, name)?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn delete_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(delete(&state.dir, &id)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_standard_vectors() {
        assert_eq!(decode_base64("dXNlcjpkc3RfYWJj"), Some(b"user:dst_abc".to_vec()));
        assert_eq!(decode_base64("Zg=="), Some(b"f".to_vec()));
        assert_eq!(decode_base64("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(decode_base64("Zm9v"), Some(b"foo".to_vec()));
        assert_eq!(decode_base64("!!!"), None);
    }

    #[test]
    fn token_name_validation_trims_and_limits() {
        assert_eq!(validate_name("  laptop  ").unwrap(), "laptop");
        assert!(validate_name("   ").is_err());
        assert!(validate_name("a\nb").is_err());
        assert!(validate_name("a\0b").is_err());
        assert!(validate_name(&"x".repeat(65)).is_err());
        assert!(validate_name(&"x".repeat(64)).is_ok());
    }
}
