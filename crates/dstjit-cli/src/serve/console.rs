//! 控制台 shard 列表、日志读取与控制台命令发送（与 `dstjit cmd` 共用发送逻辑）。

use std::ffi::CString;
use std::fs;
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
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = text.lines().map(ToString::to_string).collect();
    if lines.len() > count {
        lines.drain(..lines.len() - count);
    }
    lines
}
