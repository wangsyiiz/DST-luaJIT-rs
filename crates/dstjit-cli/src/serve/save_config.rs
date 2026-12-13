//! 存档配置表单：cluster.ini / server.ini 的 schema、取值与保真写盘。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::serve::error::ApiError;
use crate::serve::files;
use crate::serve::ini::{CLUSTER_FIELDS, Edit, Field, IniDoc, SHARD_FIELDS, unique_fields};
use crate::serve::mod_meta;
use crate::serve::saves;
use crate::serve::state::AppState;

pub fn cluster_schema(state: &AppState, cluster: &str) -> Result<Value, ApiError> {
    let dir = saves::save_dir(state, cluster)?;
    let fields: Vec<Value> = unique_fields(CLUSTER_FIELDS)
        .iter()
        .map(|field| field.schema_json())
        .collect();
    Ok(json!({
        "cluster": cluster,
        "kind": "cluster",
        "file": "cluster.ini",
        "path": dir.join("cluster.ini").to_string_lossy(),
        "fields": fields,
    }))
}

pub fn shard_schema(state: &AppState, cluster: &str, shard: &str) -> Result<Value, ApiError> {
    let dir = shard_dir(state, cluster, shard)?;
    let mut fields: Vec<Value> = unique_fields(SHARD_FIELDS)
        .iter()
        .map(|field| field.schema_json())
        .collect();
    fields.extend(mod_schema(state, &dir));
    Ok(json!({
        "cluster": cluster,
        "shard": shard,
        "kind": "shard",
        "file": "server.ini",
        "path": dir.join("server.ini").to_string_lossy(),
        "fields": fields,
    }))
}

pub fn shard_values(state: &AppState, cluster: &str, shard: &str) -> Result<Value, ApiError> {
    let dir = shard_dir(state, cluster, shard)?;
    let path = dir.join("server.ini");
    let text = read_required(&path)?;
    let doc = IniDoc::parse(&text);
    let mut values = Map::new();
    for field in unique_fields(SHARD_FIELDS) {
        add_field_value(&mut values, field, &doc);
    }
    for (id, enabled) in mod_values(&dir) {
        values.insert(format!("mod:{id}:enabled"), json!(enabled));
    }
    Ok(json!({
        "cluster": cluster,
        "shard": shard,
        "file": "server.ini",
        "values": values,
    }))
}

pub fn cluster_values(state: &AppState, cluster: &str) -> Result<Value, ApiError> {
    let dir = saves::save_dir(state, cluster)?;
    let path = dir.join("cluster.ini");
    let text = read_required(&path)?;
    let doc = IniDoc::parse(&text);
    let mut values = Map::new();
    for field in unique_fields(CLUSTER_FIELDS) {
        add_field_value(&mut values, field, &doc);
    }
    Ok(json!({
        "cluster": cluster,
        "kind": "cluster",
        "file": "cluster.ini",
        "values": values,
    }))
}

pub fn put_shard(
    state: &AppState,
    cluster: &str,
    shard: &str,
    body: &Value,
) -> Result<Value, ApiError> {
    let dir = shard_dir(state, cluster, shard)?;
    let path = dir.join("server.ini");
    let text = read_required(&path)?;
    let (values, confirm) = submission(body)?;
    let fields = unique_fields(SHARD_FIELDS);
    let mut doc = IniDoc::parse(&text);
    let mut written = Vec::new();
    let mut restart = false;
    let mut static_changed = false;
    let mut mod_edits: Vec<(String, bool)> = Vec::new();
    let mut overrides_text: Option<String> = None;
    for (key, value) in values {
        if let Some(id) = mod_key(&key) {
            let enabled = value
                .as_bool()
                .ok_or_else(|| ApiError::bad_request(format!("{key} 需要 bool")))?;
            if overrides_text.is_none() {
                overrides_text = Some(fs::read_to_string(dir.join("modoverrides.lua")).map_err(
                    |err| ApiError::bad_request(format!("读取 modoverrides.lua 失败: {err}")),
                )?);
            }
            if mod_enabled(overrides_text.as_deref().unwrap_or(""), &id).is_none() {
                return Err(ApiError::bad_request(format!("未知 mod key: {key}")));
            }
            mod_edits.push((id, enabled));
            written.push(key);
            restart = true;
            continue;
        }
        let field = find_field(&fields, &key)
            .ok_or_else(|| ApiError::bad_request(format!("未知配置键: {key}")))?;
        if field.edit == Edit::Readonly {
            return Err(ApiError::bad_request(format!("{} 是只读键", field.key)));
        }
        if field.danger && !confirm {
            return Err(ApiError::bad_request(format!(
                "{} 是危险键，需要 confirm=true",
                field.key
            )));
        }
        let formatted = field.format_value(&value)?;
        doc.set_or_append(field.section, field.key, &formatted);
        written.push(field.key.to_string());
        restart |= field.restart;
        static_changed = true;
    }
    let mut backups = Vec::new();
    if static_changed {
        backups.push(
            files::write_with_backup(&path, doc.text().as_bytes())
                .map_err(|e| ApiError::internal(format!("写入 {} 失败: {e}", path.display())))?,
        );
    }
    if !mod_edits.is_empty() {
        let mut text = overrides_text.unwrap_or_default();
        for (id, enabled) in mod_edits {
            text = set_mod_enabled(&text, &id, enabled)
                .ok_or_else(|| ApiError::bad_request(format!("modoverrides 中找不到 mod {id}")))?;
        }
        let overrides = dir.join("modoverrides.lua");
        backups.push(
            files::write_with_backup(&overrides, text.as_bytes()).map_err(|e| {
                ApiError::internal(format!("写入 {} 失败: {e}", overrides.display()))
            })?,
        );
    }
    Ok(write_response(written, restart, backups))
}

pub fn put_cluster(state: &AppState, cluster: &str, body: &Value) -> Result<Value, ApiError> {
    let dir = saves::save_dir(state, cluster)?;
    let path = dir.join("cluster.ini");
    let text = read_required(&path)?;
    let (values, confirm) = submission(body)?;
    let fields = unique_fields(CLUSTER_FIELDS);
    let mut doc = IniDoc::parse(&text);
    let mut written = Vec::new();
    let mut restart = false;
    for (key, value) in values {
        let field = find_field(&fields, &key)
            .ok_or_else(|| ApiError::bad_request(format!("未知配置键: {key}")))?;
        if field.edit == Edit::Readonly {
            return Err(ApiError::bad_request(format!("{} 是只读键", field.key)));
        }
        if field.danger && !confirm {
            return Err(ApiError::bad_request(format!(
                "{} 是危险键，需要 confirm=true",
                field.key
            )));
        }
        let formatted = field.format_value(&value)?;
        doc.set_or_append(field.section, field.key, &formatted);
        written.push(field.key.to_string());
        restart |= field.restart;
    }
    let text = doc.text();
    let backup = if written.is_empty() {
        None
    } else {
        files::write_with_backup(&path, text.as_bytes())
            .map_err(|e| ApiError::internal(format!("写入 {} 失败: {e}", path.display())))?
    };
    Ok(write_response(written, restart, vec![backup]))
}

fn submission(body: &Value) -> Result<(Map<String, Value>, bool), ApiError> {
    let values = body
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| ApiError::bad_request("缺少 values 对象"))?;
    let confirm = body
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok((values, confirm))
}

pub(crate) fn write_response(
    written: Vec<String>,
    restart: bool,
    backups: Vec<Option<PathBuf>>,
) -> Value {
    let paths: Vec<String> = backups
        .into_iter()
        .flatten()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    json!({
        "written": written,
        "restart_required": restart,
        "backup": paths.first(),
        "backups": paths,
    })
}

fn read_required(path: &Path) -> Result<String, ApiError> {
    fs::read_to_string(path)
        .map_err(|err| ApiError::not_found(format!("读取 {} 失败: {err}", path.display())))
}

pub(crate) fn shard_dir(state: &AppState, cluster: &str, shard: &str) -> Result<PathBuf, ApiError> {
    if !saves::valid_name(shard) {
        return Err(ApiError::bad_request(format!("非法 shard 名: {shard}")));
    }
    let root = saves::save_dir(state, cluster)?;
    let dir = root.join(shard);
    if !dir.is_dir() || !dir.join("server.ini").is_file() {
        return Err(ApiError::not_found(format!(
            "shard 不存在或缺少 server.ini: {cluster}/{shard}"
        )));
    }
    Ok(dir)
}

fn add_field_value(values: &mut Map<String, Value>, field: &Field, doc: &IniDoc) {
    let value = doc
        .raw(field.section, field.key)
        .map(|raw| field.parse_raw(&raw))
        .unwrap_or_else(|| field.default_json());
    values.insert(field.key.to_string(), value);
}

fn find_field<'a>(fields: &'a [&'a Field], key: &str) -> Option<&'a Field> {
    let (section, bare) = match key.split_once('.') {
        Some((section, bare)) => (Some(section), bare),
        None => (None, key),
    };
    fields.iter().copied().find(|field| {
        field.key.eq_ignore_ascii_case(bare)
            && section.is_none_or(|section| field.section.eq_ignore_ascii_case(section))
    })
}

const MOD_PREFIX: &str = "mod:";
const MOD_SUFFIX: &str = ":enabled";

fn mod_key(key: &str) -> Option<String> {
    let rest = key.strip_prefix(MOD_PREFIX)?;
    let id = rest.strip_suffix(MOD_SUFFIX)?;
    (!id.is_empty() && id.chars().all(|ch| ch.is_ascii_digit())).then(|| id.to_string())
}

fn mod_schema(state: &AppState, shard_dir: &Path) -> Vec<Value> {
    let locale = mod_meta::locale_from_cluster_dir(shard_dir.parent());
    mod_values(shard_dir)
        .into_iter()
        .map(|(id, _)| {
            let name = mod_meta::query(&state.dir, &id, &locale)
                .ok()
                .filter(|metadata| metadata.ok && !metadata.name.is_empty())
                .map(|metadata| metadata.name)
                .unwrap_or_else(|| id.clone());
            json!({
                "key": format!("{MOD_PREFIX}{id}{MOD_SUFFIX}"),
                "section": "MODS",
                "type": "bool",
                "default": true,
                "label": name,
                "help": "控制该模组是否启用（只改启用状态）",
                "edit": "editable",
                "restart": true,
                "danger": false,
            })
        })
        .collect()
}

fn mod_values(shard_dir: &Path) -> Vec<(String, bool)> {
    let Ok(text) = fs::read_to_string(shard_dir.join("modoverrides.lua")) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 3 < bytes.len() {
        if bytes[index] == b'['
            && bytes[index + 1] == b'"'
            && let Some(end) = text[index + 2..].find("\"]")
        {
            let candidate = &text[index + 2..index + 2 + end];
            if !candidate.is_empty() && candidate.chars().all(|ch| ch.is_ascii_digit()) {
                ids.push(candidate.to_string());
                index += 2 + end + 2;
                continue;
            }
        }
        index += 1;
    }
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| mod_enabled(&text, &id).map(|enabled| (id, enabled)))
        .collect()
}

fn mod_block(text: &str, id: &str) -> Option<(usize, usize)> {
    let needle = format!("[\"{id}\"]");
    let start = text.find(&needle)? + needle.len();
    let open = start + text[start..].find('{')?;
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (offset, ch) in text[open..].char_indices() {
        match quote {
            Some(open_quote) => {
                if ch == open_quote {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some((open, open + offset));
                    }
                }
                _ => {}
            },
        }
    }
    None
}

fn mod_enabled(text: &str, id: &str) -> Option<bool> {
    let (open, close) = mod_block(text, id)?;
    let block = &text[open + 1..close];
    enabled_value(block)
        .map(|(start, end)| block[start..end].eq_ignore_ascii_case("true"))
        .or(Some(true))
}

fn enabled_value(block: &str) -> Option<(usize, usize)> {
    let mut search = 0;
    while let Some(found) = block[search..].find("enabled") {
        let start = search + found;
        let before_ok = start == 0
            || !block[..start]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
        let after = start + "enabled".len();
        if before_ok {
            let rest = &block[after..];
            let eq = rest.find('=')?;
            if rest[..eq].trim().is_empty() {
                let value_start = after + eq + 1;
                let value_rest = &block[value_start..];
                let skip = value_rest.len() - value_rest.trim_start().len();
                let value_start = value_start + skip;
                let value_rest = &block[value_start..];
                let taken = value_rest
                    .chars()
                    .take_while(|ch| ch.is_alphanumeric())
                    .count();
                if taken > 0 {
                    return Some((value_start, value_start + taken));
                }
            }
        }
        search = after;
    }
    None
}

fn set_mod_enabled(text: &str, id: &str, enabled: bool) -> Option<String> {
    let (open, close) = mod_block(text, id)?;
    let block = &text[open + 1..close];
    let value = if enabled { "true" } else { "false" };
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..open + 1]);
    match enabled_value(block) {
        Some((start, end)) => {
            out.push_str(&block[..start]);
            out.push_str(value);
            out.push_str(&block[end..]);
        }
        None => {
            out.push_str(" enabled = ");
            out.push_str(value);
            out.push(',');
            out.push_str(block);
        }
    }
    out.push_str(&text[close..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_single_line_mod_enabled() {
        let text = "return {\n  [\"123\"] = { enabled = true, configuration_options = {} },\n}\n";
        assert_eq!(mod_enabled(text, "123"), Some(true));
        let out = set_mod_enabled(text, "123", false).unwrap();
        assert!(out.contains("enabled = false"));
        assert!(out.contains("configuration_options = {}"));
        assert_eq!(mod_enabled(&out, "123"), Some(false));
    }

    #[test]
    fn inserts_enabled_when_missing() {
        let text = "return { [\"9\"] = { configuration_options = { a = 1 } } }\n";
        assert_eq!(mod_enabled(text, "9"), Some(true));
        let out = set_mod_enabled(text, "9", false).unwrap();
        assert_eq!(mod_enabled(&out, "9"), Some(false));
        assert!(out.contains("configuration_options = { a = 1 }"));
    }
}
