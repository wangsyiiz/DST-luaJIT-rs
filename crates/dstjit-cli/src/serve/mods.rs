//! 模组 API：复用 15c 的 `<install>/mods/` + 各 shard `modoverrides.lua` 实现。

use std::collections::HashMap;
use std::fs;

use serde_json::{Map, Value, json};

use crate::cluster::{self, Cluster};
use crate::mod_cmd;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

pub fn list(state: &AppState) -> Result<Value, ApiError> {
    let mods_dir = state.dir.join("mods");
    let cluster = state.resolve_cluster(None).ok();
    let mut ids = mod_cmd::list_modids(&mods_dir)?;
    for id in setup_ids(&mods_dir) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.sort();
    let mods: Vec<Value> = ids
        .iter()
        .map(|id| record(&mods_dir, id, cluster.as_ref()))
        .collect();
    Ok(json!({ "mods": mods }))
}

pub fn add(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let raw_id = match body.get("id") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => return Err(ApiError::bad_request("缺少 mod id（字符串）")),
    };
    let id = mod_cmd::parse_modid(&raw_id)?;
    let enable = body.get("enable").and_then(Value::as_bool).unwrap_or(false);
    let shard_selector = body.get("shard").and_then(Value::as_str).unwrap_or("all");

    let targets = if enable {
        let cluster = state.resolve_cluster(None)?;
        Some(
            cluster::select_shards(&cluster, Some(shard_selector))?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };

    let mods_dir = state.dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| {
        ApiError::internal(format!("无法创建 mod 目录 {}: {e}", mods_dir.display()))
    })?;
    mod_cmd::update_setup(&mods_dir, &id, true)?;

    let mut enabled_now: Vec<String> = Vec::new();
    if let Some(targets) = targets {
        for shard in targets {
            mod_cmd::write_override(&shard.dir, &id)?;
            enabled_now.push(shard.name.clone());
        }
    }

    let cluster = state.resolve_cluster(None).ok();
    let mut result = record(&mods_dir, &id, cluster.as_ref());
    if let Some(object) = result.as_object_mut() {
        object.insert("enabled_now".into(), json!(enabled_now));
    }
    Ok(result)
}

pub fn delete(
    state: &AppState,
    id: &str,
    query: &HashMap<String, String>,
) -> Result<Value, ApiError> {
    let id = mod_cmd::parse_modid(id)?;
    let purge = query
        .get("purge_overrides")
        .is_some_and(|value| value == "true" || value == "1");
    let shard_selector = query.get("shard").map(String::as_str).unwrap_or("all");
    let mods_dir = state.dir.join("mods");
    let mod_dir = mods_dir.join(&id);
    let targets = if purge {
        let cluster = state.resolve_cluster(None)?;
        Some(
            cluster::select_shards(&cluster, Some(shard_selector))?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let had_setup = setup_ids(&mods_dir).iter().any(|known| known == &id);
    let mut removed = false;
    if mod_dir.exists() {
        fs::remove_dir_all(&mod_dir)
            .map_err(|e| ApiError::internal(format!("删除 {} 失败: {e}", mod_dir.display())))?;
        removed = true;
    }
    mod_cmd::update_setup(&mods_dir, &id, false)?;
    removed = removed || had_setup;

    let mut purged = Vec::new();
    if let Some(targets) = targets {
        for shard in targets {
            mod_cmd::remove_override(&shard.dir, &id)?;
            purged.push(shard.name.clone());
        }
    }
    Ok(json!({
        "ok": true,
        "id": id,
        "removed": removed,
        "purged": purged,
    }))
}

fn record(mods_dir: &std::path::Path, id: &str, cluster: Option<&Cluster>) -> Value {
    let mod_dir = mods_dir.join(id);
    let name = mod_cmd::mod_name(&mod_dir).unwrap_or_default();
    let size_kb = mod_cmd::dir_size(&mod_dir).div_ceil(1024);
    let mut enabled = Map::new();
    if let Some(cluster) = cluster {
        for shard in &cluster.shards {
            enabled.insert(
                shard.name.clone(),
                json!(mod_cmd::override_enabled(&shard.dir, id)),
            );
        }
    }
    json!({
        "id": id,
        "name": name,
        "size_kb": size_kb,
        "enabled": enabled,
        "installed": mod_dir.is_dir(),
    })
}

/// `dedicated_server_mods_setup.lua` 里登记的 modid（尚未下载的也会列出）。
fn setup_ids(mods_dir: &std::path::Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(mod_cmd::setup_path(mods_dir)) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !(line.contains("ServerModSetup(")
            || line.contains("ServerModCollectionSetup(")
            || line.contains("workshop_download_item"))
        {
            continue;
        }
        let Some(start) = line.find('"') else {
            continue;
        };
        let digits: String = line[start + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            ids.push(digits);
        }
    }
    ids
}
