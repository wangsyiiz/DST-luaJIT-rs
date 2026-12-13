//! 模组 API：复用 15c 的 `<install>/mods/` + 各 shard `modoverrides.lua` 实现。

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::cluster;
use crate::mod_cmd;
use crate::serve::error::ApiError;
use crate::serve::mod_icons;
use crate::serve::state::AppState;

pub fn list(state: &AppState) -> Result<Value, ApiError> {
    let mods_dir = state.dir.join("mods");
    let cluster = state.resolve_cluster(None).ok();
    let mut ids = mod_cmd::list_modids(&mods_dir)?;
    for id in mod_cmd::setup_ids(&mods_dir) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.sort();
    let mods: Vec<Value> = ids
        .iter()
        .map(|id| {
            with_icon(
                mod_cmd::mod_record(&mods_dir, id, cluster.as_ref()),
                &mods_dir,
                id,
            )
        })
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
    let mut result = mod_cmd::mod_record(&mods_dir, &id, cluster.as_ref());
    if let Some(object) = result.as_object_mut() {
        object.insert("enabled_now".into(), json!(enabled_now));
    }
    result = with_icon(result, &mods_dir, &id);
    Ok(result)
}

fn with_icon(mut record: Value, mods_dir: &Path, id: &str) -> Value {
    if let Some(object) = record.as_object_mut() {
        object.insert("icon_url".into(), json!(mod_icons::icon_url(mods_dir, id)));
    }
    record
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
    let had_setup = mod_cmd::setup_ids(&mods_dir)
        .iter()
        .any(|known| known == &id);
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
