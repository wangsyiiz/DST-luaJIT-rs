//! serve 全局 git 配置（存 `serve.sqlite3` 的 `serve_settings`）与
//! 工程级 repo-local `user.name` / `user.email` 读写（直接调用系统 git）。

use std::path::{Path, PathBuf};
use std::process::Command;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, State};
use serde_json::{Value, json};

use crate::dev;
use crate::serve::db;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

const SETTING_NAME: &str = "git.user_name";
const SETTING_EMAIL: &str = "git.user_email";

fn validate_name(raw: &str) -> Result<String, ApiError> {
    dev::validate_git_name(raw).map_err(|error| ApiError::bad_request(error.message))
}

fn validate_email(raw: &str) -> Result<String, ApiError> {
    dev::validate_git_email(raw).map_err(|error| ApiError::bad_request(error.message))
}

pub fn global_get(dir: &Path) -> Result<Value, ApiError> {
    let conn = db::connect(dir)?;
    let name = db::get_setting(&conn, SETTING_NAME)?.unwrap_or_default();
    let email = db::get_setting(&conn, SETTING_EMAIL)?.unwrap_or_default();
    Ok(json!({ "name": name, "email": email }))
}

fn apply_global_field(
    conn: &rusqlite::Connection,
    key: &str,
    raw: &Value,
    validator: fn(&str) -> Result<String, ApiError>,
) -> Result<(), ApiError> {
    match raw {
        Value::Null => db::delete_setting(conn, key),
        Value::String(text) => {
            let value = validator(text)?;
            if value.is_empty() {
                db::delete_setting(conn, key)
            } else {
                db::set_setting(conn, key, &value)
            }
        }
        _ => Err(ApiError::bad_request(format!(
            "{} 必须是字符串或 null",
            if key == SETTING_NAME { "name" } else { "email" }
        ))),
    }
}

pub fn global_put(dir: &Path, body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let mut conn = db::connect(dir)?;
    let tx = conn.transaction().map_err(db::sqlite_err)?;
    if let Some(raw) = body.get("name") {
        apply_global_field(&tx, SETTING_NAME, raw, validate_name)?;
    }
    if let Some(raw) = body.get("email") {
        apply_global_field(&tx, SETTING_EMAIL, raw, validate_email)?;
    }
    tx.commit().map_err(db::sqlite_err)?;
    global_get(dir)
}

fn repo_path(dir: &Path, folder: &str) -> Result<PathBuf, ApiError> {
    dev::validate_folder(folder).map_err(|error| ApiError::bad_request(error.message))?;
    let repo = dir.join("dev_mods").join(folder);
    if !repo.is_dir() {
        return Err(ApiError::not_found(format!(
            "dev 工程不存在: {}",
            repo.display()
        )));
    }
    Ok(repo)
}

fn git_output(repo: &Path, args: &[&str]) -> Result<std::process::Output, ApiError> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|error| ApiError::internal(format!("无法运行 git: {error}")))
}

fn stderr_text(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_string()
}

fn ensure_git_repo(repo: &Path) -> Result<(), ApiError> {
    let output = git_output(repo, &["rev-parse", "--is-inside-work-tree"])?;
    if output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "true" {
        return Ok(());
    }
    let detail = stderr_text(&output);
    let suffix = if detail.is_empty() {
        String::new()
    } else {
        format!("（{detail}）")
    };
    Err(ApiError::bad_request(format!(
        "工程不是 git 仓库: {}{suffix}",
        repo.display()
    )))
}

fn git_get_local(repo: &Path, key: &str) -> Result<String, ApiError> {
    let output = git_output(repo, &["config", "--local", "--get", key])?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    if output.status.code() == Some(1) {
        return Ok(String::new());
    }
    let detail = stderr_text(&output);
    Err(ApiError::internal(format!(
        "git config --local --get {key} 失败: {detail}"
    )))
}

fn git_set_local(repo: &Path, key: &str, value: &str) -> Result<(), ApiError> {
    let output = git_output(repo, &["config", "--local", key, value])?;
    if output.status.success() {
        return Ok(());
    }
    let detail = stderr_text(&output);
    Err(ApiError::internal(format!(
        "git config --local {key} 失败: {detail}"
    )))
}

fn git_unset_local(repo: &Path, key: &str) -> Result<(), ApiError> {
    let output = git_output(repo, &["config", "--local", "--unset", key])?;
    if output.status.success() || output.status.code() == Some(5) {
        return Ok(());
    }
    let detail = stderr_text(&output);
    Err(ApiError::internal(format!(
        "git config --local --unset {key} 失败: {detail}"
    )))
}

fn set_or_unset(repo: &Path, key: &str, value: &str) -> Result<(), ApiError> {
    if value.is_empty() {
        git_unset_local(repo, key)
    } else {
        git_set_local(repo, key, value)
    }
}

pub fn project_get(dir: &Path, folder: &str) -> Result<Value, ApiError> {
    let repo = repo_path(dir, folder)?;
    ensure_git_repo(&repo)?;
    let local_name = git_get_local(&repo, "user.name")?;
    let local_email = git_get_local(&repo, "user.email")?;
    let global = global_get(dir)?;
    let global_name = global["name"].as_str().unwrap_or("").to_string();
    let global_email = global["email"].as_str().unwrap_or("").to_string();
    let effective_name = if local_name.is_empty() {
        global_name.clone()
    } else {
        local_name.clone()
    };
    let effective_email = if local_email.is_empty() {
        global_email.clone()
    } else {
        local_email.clone()
    };
    Ok(json!({
        "folder": folder,
        "local": { "name": local_name, "email": local_email },
        "global": { "name": global_name, "email": global_email },
        "effective": { "name": effective_name, "email": effective_email },
    }))
}

enum FieldUpdate {
    Unchanged,
    Clear,
    Set(String),
}

fn parse_field(
    body: &Value,
    key: &str,
    validator: fn(&str) -> Result<String, ApiError>,
) -> Result<FieldUpdate, ApiError> {
    match body.get(key) {
        None => Ok(FieldUpdate::Unchanged),
        Some(Value::Null) => Ok(FieldUpdate::Clear),
        Some(Value::String(text)) => {
            let value = validator(text)?;
            if value.is_empty() {
                Ok(FieldUpdate::Clear)
            } else {
                Ok(FieldUpdate::Set(value))
            }
        }
        Some(_) => Err(ApiError::bad_request(format!(
            "{key} 必须是字符串或 null"
        ))),
    }
}

pub fn project_put(dir: &Path, folder: &str, body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(ApiError::bad_request("请求体必须是 JSON 对象"));
    }
    let repo = repo_path(dir, folder)?;
    ensure_git_repo(&repo)?;

    let use_global = match body.get("useGlobal") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(ApiError::bad_request("useGlobal 必须是布尔值")),
    };
    let name_update = parse_field(body, "name", validate_name)?;
    let email_update = parse_field(body, "email", validate_email)?;

    let global = global_get(dir)?;
    if use_global {
        let global_name = global["name"].as_str().unwrap_or("");
        let global_email = global["email"].as_str().unwrap_or("");
        set_or_unset(&repo, "user.name", global_name)?;
        set_or_unset(&repo, "user.email", global_email)?;
    }
    match name_update {
        FieldUpdate::Unchanged => {}
        FieldUpdate::Clear => git_unset_local(&repo, "user.name")?,
        FieldUpdate::Set(value) => git_set_local(&repo, "user.name", &value)?,
    }
    match email_update {
        FieldUpdate::Unchanged => {}
        FieldUpdate::Clear => git_unset_local(&repo, "user.email")?,
        FieldUpdate::Set(value) => git_set_local(&repo, "user.email", &value)?,
    }
    project_get(dir, folder)
}

pub async fn get_global(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(global_get(&state.dir)?))
}

pub async fn put_global(
    State(state): State<AppState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = payload
        .map_err(|rejection| ApiError::bad_request(format!("请求体不是合法 JSON: {rejection}")))?;
    Ok(Json(global_put(&state.dir, &body)?))
}

pub async fn get_project(
    State(state): State<AppState>,
    AxumPath(folder): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(project_get(&state.dir, &folder)?))
}

pub async fn put_project(
    State(state): State<AppState>,
    AxumPath(folder): AxumPath<String>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = payload
        .map_err(|rejection| ApiError::bad_request(format!("请求体不是合法 JSON: {rejection}")))?;
    Ok(Json(project_put(&state.dir, &folder, &body)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_field_trims_and_clears() {
        let update = parse_field(&json!({"name": "  Alice  "}), "name", validate_name).unwrap();
        assert!(matches!(update, FieldUpdate::Set(value) if value == "Alice"));
        let clear = parse_field(&json!({"name": ""}), "name", validate_name).unwrap();
        assert!(matches!(clear, FieldUpdate::Clear));
        let null = parse_field(&json!({"name": null}), "name", validate_name).unwrap();
        assert!(matches!(null, FieldUpdate::Clear));
        let unchanged = parse_field(&json!({}), "name", validate_name).unwrap();
        assert!(matches!(unchanged, FieldUpdate::Unchanged));
        assert!(parse_field(&json!({"name": 1}), "name", validate_name).is_err());
        assert!(parse_field(&json!({"name": "a\nb"}), "name", validate_name).is_err());
        assert!(parse_field(&json!({"name": "x".repeat(101)}), "name", validate_name).is_err());
    }
}
