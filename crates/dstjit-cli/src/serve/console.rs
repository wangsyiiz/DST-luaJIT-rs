//! 控制台 shard 列表、日志读取与控制台命令发送（与 `dstjit cmd` 共用发送逻辑）。

use std::ffi::CString;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::cluster::{self, Cluster};
use crate::cmd;
use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::saves;
use crate::serve::state::AppState;
use crate::util::ServerPaths;

/// console.json 的 active_cluster → 最近一次 start 的 cluster；
/// 都没有时返回 400 `{"error":"no active cluster"}`。
pub fn console_cluster(state: &AppState) -> Result<Cluster, ApiError> {
    if let Some(active) = saves::active_cluster(state) {
        let root = state.saves_root.join(&active);
        if root.is_dir() {
            return cluster::resolve_root(&root).map_err(ApiError::from);
        }
        return Err(ApiError::bad_request(format!(
            "no active cluster: `{active}` 不存在"
        )));
    }
    if let Some(last) = state.last_cluster_name() {
        let root = state.saves_root.join(&last);
        if saves::is_save_name(&last) && root.is_dir() {
            return cluster::resolve_root(&root).map_err(ApiError::from);
        }
        return cluster::resolve(&state.dir, Some(&last)).map_err(ApiError::from);
    }
    Err(ApiError::bad_request("no active cluster"))
}

pub fn shards_value(state: &AppState) -> Result<Value, ApiError> {
    let cluster = console_cluster(state)?;
    let lib = ServerPaths::new(&state.dir).lib;
    let shards: Vec<Value> = cluster
        .shards
        .iter()
        .map(|shard| {
            let channel = channel_path(&lib, &cluster.name, &shard.name);
            let log_path = state.log_path(&cluster.name, &shard.name);
            json!({
                "name": shard.name,
                "is_master": shard.is_master,
                "channel_ready": channel_ready(&channel),
                "log_path": log_path.to_string_lossy(),
                "log_exists": log_path.is_file(),
            })
        })
        .collect();
    Ok(json!({ "cluster": cluster.name, "shards": shards }))
}

pub fn logs_value(state: &AppState, shard: &str, lines: usize) -> Result<Value, ApiError> {
    let cluster = console_cluster(state)?;
    let path = state.log_path(&cluster.name, shard);
    let lines = tail_lines(&path, lines);
    Ok(json!({
        "cluster": cluster.name,
        "shard": shard,
        "path": path.to_string_lossy(),
        "lines": lines,
    }))
}

/// 语义与 `dstjit cmd` 一致：逐 shard 交给 CLI 写 FIFO，可选等待新日志。
pub fn cmd_value(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("text is required"))?;
    if text.trim().is_empty() {
        return Err(ApiError::bad_request("text is empty"));
    }
    if text.len() > 8 * 1024 {
        return Err(ApiError::bad_request("text is too long (max 8 KB)"));
    }
    let selector = body
        .get("shard")
        .and_then(Value::as_str)
        .unwrap_or("master");
    let wait = body.get("wait").and_then(Value::as_bool).unwrap_or(false);
    let timeout_ms = body
        .get("timeout_ms")
        .and_then(Value::as_f64)
        .unwrap_or(5000.0)
        .clamp(0.0, 600_000.0);

    let cluster = console_cluster(state)?;
    let selected = cluster::select_shards(&cluster, Some(selector))?;
    let mut sent = Vec::new();
    let mut missing: Option<String> = None;
    for shard in selected {
        let mut args = vec![
            "cmd".to_string(),
            "--json".to_string(),
            "--text-file".to_string(),
            "-".to_string(),
            "--dir".to_string(),
            state.dir.to_string_lossy().into_owned(),
            "--cluster".to_string(),
            cluster.root.to_string_lossy().into_owned(),
            "--shard".to_string(),
            shard.name.clone(),
        ];
        if wait {
            args.push("--wait".to_string());
            args.push("--timeout".to_string());
            args.push(format!("{timeout_ms}ms"));
        }
        let run = cli::run(&args, Some(text))?;
        let values = run.json_lines()?;
        let Some(value) = values.first() else {
            if !run.success {
                return Err(run.failure("dstjit cmd"));
            }
            missing.get_or_insert_with(|| shard.name.clone());
            continue;
        };
        if value.get("ok").and_then(Value::as_bool) != Some(true) {
            missing.get_or_insert_with(|| shard.name.clone());
            continue;
        }
        let lines: Vec<String> = if wait {
            value
                .get("lines")
                .and_then(Value::as_array)
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(|line| line.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        sent.push(json!({ "shard": shard.name, "ok": true, "lines": lines }));
    }
    if let Some(shard) = missing {
        return Err(
            ApiError::conflict("console channel not found").with_detail("shard", json!(shard))
        );
    }
    Ok(json!({ "sent": sent, "error": Value::Null }))
}

pub(crate) fn channel_path(lib: &Path, cluster: &str, shard: &str) -> PathBuf {
    lib.join(format!("console.{cluster}.{shard}"))
}

fn channel_ready(path: &Path) -> bool {
    cmd::is_fifo(path) && access_writable(path)
}

fn access_writable(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

pub(crate) fn tail_lines(path: &Path, count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else {
        return Vec::new();
    };
    if len == 0 {
        return Vec::new();
    }
    const CHUNK: u64 = 64 * 1024;
    let mut pos = len;
    let mut buf: Vec<u8> = Vec::new();
    while pos > 0 {
        let read_len = CHUNK.min(pos);
        pos -= read_len;
        let mut chunk = vec![0u8; read_len as usize];
        if file.seek(SeekFrom::Start(pos)).is_err() || file.read_exact(&mut chunk).is_err() {
            return Vec::new();
        }
        chunk.extend_from_slice(&buf);
        buf = chunk;
        let ends_with_newline = buf.last() == Some(&b'\n');
        let line_count =
            buf.iter().filter(|&&b| b == b'\n').count() + usize::from(!ends_with_newline);
        if line_count > count {
            break;
        }
    }
    let mut parts: Vec<&[u8]> = buf.split(|&b| b == b'\n').collect();
    if buf.ends_with(b"\n") {
        parts.pop();
    }
    let mut lines: Vec<String> = parts
        .into_iter()
        .map(|part| {
            let part = part.strip_suffix(b"\r").unwrap_or(part);
            String::from_utf8_lossy(part).into_owned()
        })
        .collect();
    if lines.len() > count {
        lines.drain(..lines.len() - count);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(label: &str, content: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-tail-{label}-{}-{stamp}.log",
            std::process::id()
        ));
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn tail_lines_returns_last_n_lines() {
        let path = temp_file("basic", "a\nb\nc\nd\n");
        assert_eq!(tail_lines(&path, 2), vec!["c", "d"]);
        assert_eq!(tail_lines(&path, 4), vec!["a", "b", "c", "d"]);
        assert_eq!(tail_lines(&path, 99), vec!["a", "b", "c", "d"]);
        assert!(tail_lines(&path, 0).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn tail_lines_handles_crlf_unterminated_missing_and_large_files() {
        let crlf = temp_file("crlf", "a\r\nb\r\nc\r\n");
        assert_eq!(tail_lines(&crlf, 2), vec!["b", "c"]);
        let _ = fs::remove_file(&crlf);

        let unterminated = temp_file("unterminated", "a\nb\nc");
        assert_eq!(tail_lines(&unterminated, 2), vec!["b", "c"]);
        let _ = fs::remove_file(&unterminated);

        let missing = std::env::temp_dir().join("dstjit-tail-does-not-exist.log");
        assert!(tail_lines(&missing, 10).is_empty());

        // 超过单个读取块（64KB），确保从文件尾向前 seek 的结果正确。
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let large = std::env::temp_dir().join(format!(
            "dstjit-tail-large-{}-{stamp}.log",
            std::process::id()
        ));
        let mut file = fs::File::create(&large).unwrap();
        for index in 0..3000 {
            writeln!(file, "line-{index:04}-{}", "x".repeat(40)).unwrap();
        }
        drop(file);
        let tail = tail_lines(&large, 3);
        assert_eq!(tail.len(), 3);
        assert!(tail[0].starts_with("line-2997-"));
        assert!(tail[2].starts_with("line-2999-"));
        let _ = fs::remove_file(&large);
    }
}
