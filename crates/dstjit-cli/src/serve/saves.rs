//! Web 独占的多存档：发现 `--saves-root` 下的 `Cluster_*`，active_cluster 存
//! `serve.sqlite3` 的 `serve_settings`。

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

use crate::cluster::{self, Cluster};
use crate::serve::db;
use crate::serve::error::ApiError;
use crate::serve::state::{AppState, ConsoleState};

pub const CLUSTER_PREFIX: &str = "Cluster_";

pub fn default_root() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".klei/DoNotStarveTogether");
    }
    PathBuf::from(".klei/DoNotStarveTogether")
}

/// 只接受单层普通目录名，拒绝 `..` 与路径分隔符。
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && Path::new(name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && Path::new(name).components().count() == 1
}

pub fn is_save_name(name: &str) -> bool {
    name.starts_with(CLUSTER_PREFIX) && valid_name(name)
}

/// 存档目录必须真实存在且以 `Cluster_` 开头。
pub fn save_dir(state: &AppState, name: &str) -> Result<PathBuf, ApiError> {
    if !is_save_name(name) {
        return Err(ApiError::bad_request(format!("非法存档名: {name}")));
    }
    let dir = state.saves_root.join(name);
    if !dir.is_dir() {
        return Err(ApiError::not_found(format!("存档不存在: {name}")));
    }
    Ok(dir)
}

pub fn load_cluster(state: &AppState, name: &str) -> Result<Cluster, ApiError> {
    let dir = save_dir(state, name)?;
    cluster::resolve_root(&dir).map_err(ApiError::from)
}

pub fn active_cluster(state: &ConsoleState) -> Option<String> {
    let conn = db::connect(&state.dir).ok()?;
    db::get_setting(&conn, "active_cluster")
        .ok()
        .flatten()
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
}

pub fn set_active(state: &ConsoleState, name: &str) -> Result<(), ApiError> {
    let conn = db::connect(&state.dir)?;
    db::set_setting(&conn, "active_cluster", name)
}

pub fn list(state: &AppState) -> Result<Value, ApiError> {
    let active = active_cluster(state);
    let current = state.current_cluster_name();
    let running = state.running();
    let entries = match fs::read_dir(&state.saves_root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Value::Array(Vec::new()));
        }
        Err(err) => {
            return Err(ApiError::internal(format!(
                "读取存档根目录 {} 失败: {err}",
                state.saves_root.display()
            )));
        }
    };
    let mut saves = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !path.is_dir() || !is_save_name(name) {
            continue;
        }
        let shards = cluster::discover_shards(&path)
            .map(|shards| {
                shards
                    .into_iter()
                    .map(|shard| json!({ "name": shard.name, "is_master": shard.is_master }))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let bytes = crate::mod_cmd::dir_size(&path);
        let mtime = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        saves.push(json!({
            "cluster": name,
            "shards": shards,
            "active": active.as_deref() == Some(name),
            "size_mb": (bytes as f64 / 1_048_576.0 * 100.0).round() / 100.0,
            "mtime": mtime,
            "running": running && current.as_deref() == Some(name),
        }));
    }
    saves.sort_by(|left, right| {
        left["cluster"]
            .as_str()
            .unwrap_or("")
            .cmp(right["cluster"].as_str().unwrap_or(""))
    });
    Ok(Value::Array(saves))
}

pub fn apply(state: &AppState, cluster: &str) -> Result<Value, ApiError> {
    let _ = save_dir(state, cluster)?;
    set_active(state, cluster)?;
    let restart_required =
        state.running() && state.current_cluster_name().as_deref() != Some(cluster);
    let mut body = json!({
        "active_cluster": cluster,
        "restart_required": restart_required,
    });
    if restart_required && let Some(object) = body.as_object_mut() {
        object.insert(
            "message".into(),
            json!("restart to take effect（先 stop 再 start）"),
        );
    }
    Ok(body)
}

pub fn delete(state: &AppState, cluster: &str) -> Result<Value, ApiError> {
    let dir = save_dir(state, cluster)?;
    if state.running() && state.current_cluster_name().as_deref() == Some(cluster) {
        return Err(ApiError::conflict(format!("存档正在运行，不能删除: {cluster}")));
    }
    let was_active = active_cluster(state).as_deref() == Some(cluster);
    fs::remove_dir_all(&dir)
        .map_err(|err| ApiError::internal(format!("删除存档 {cluster} 失败: {err}")))?;
    let mut active_cleared = false;
    if was_active {
        let conn = db::connect(&state.dir)?;
        db::delete_setting(&conn, "active_cluster")?;
        active_cleared = true;
    }
    Ok(json!({
        "ok": true,
        "cluster": cluster,
        "active_cleared": active_cleared,
    }))
}

pub fn active_json(state: &AppState) -> Result<Value, ApiError> {
    match active_cluster(state) {
        Some(cluster) => Ok(json!({ "cluster": cluster })),
        None => Err(ApiError::not_found("no active save selected")),
    }
}
