//! `dstjit.json` 配置表单 API：键/默认值来自 dstjit-host 的唯一 schema。

use std::fs;
use std::path::{Path, PathBuf};

use dstjit_host::config::{
    UI_FIELDS, UiField, UiKind, resolve_ui_path, ui_default, ui_enum_canonical, ui_int_range,
    ui_schema_options,
};
use serde_json::{Map, Value, json};

use crate::serve::error::ApiError;
use crate::serve::files;
use crate::serve::state::AppState;

pub fn config_path(state: &AppState) -> PathBuf {
    crate::util::ServerPaths::new(&state.dir)
        .lib
        .join("dstjit.json")
}

pub fn schema(state: &AppState) -> Value {
    let fields: Vec<Value> = UI_FIELDS
        .iter()
        .map(|field| {
            let mut value = json!({
                "key": field.key,
                "section": "CONFIG",
                "type": field.kind.as_str(),
                "default": default_json(state, field),
                "label": field.label,
                "help": field.help,
                "edit": "editable",
                "restart": true,
                "danger": false,
                "path": field.path,
            });
            if field.kind == UiKind::Enum
                && let Some(object) = value.as_object_mut()
            {
                object.insert("options".into(), json!(ui_schema_options(field)));
            }
            if field.kind == UiKind::Int
                && let Some((min, max)) = ui_int_range(field.key)
                && let Some(object) = value.as_object_mut()
            {
                object.insert("range".into(), json!({ "min": min, "max": max }));
            }
            value
        })
        .collect();
    json!({
        "kind": "dstjit",
        "path": config_path(state).to_string_lossy(),
        "fields": fields,
    })
}

pub fn values(state: &AppState) -> Result<Value, ApiError> {
    let path = config_path(state);
    let (object, exists) = read_object(&path)?;
    let mut values = Map::new();
    for field in UI_FIELDS {
        let value = object
            .as_ref()
            .and_then(|object| get_nested(object, field.key))
            .unwrap_or_else(|| default_json(state, field));
        values.insert(field.key.to_string(), value);
    }
    Ok(json!({
        "path": path.to_string_lossy(),
        "exists": exists,
        "values": values,
    }))
}

pub fn put(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let values = body
        .get("values")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| ApiError::bad_request("缺少 values 对象"))?;
    let path = config_path(state);
    let (mut object, _) = read_object(&path)?;
    let object = object.get_or_insert_with(Map::new);
    let mut written = Vec::new();
    let mut tick_probe_update = None;
    for (key, value) in values {
        let field = UI_FIELDS
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(&key))
            .ok_or_else(|| ApiError::bad_request(format!("未知配置键: {key}")))?;
        let value = validate(field, &value)?;
        if field.key == "tick_probe" {
            tick_probe_update = value.as_bool();
        }
        set_nested(object, field.key, value);
        written.push(field.key.to_string());
    }
    let backup = if written.is_empty() {
        None
    } else {
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&Value::Object(object.clone()))
                .map_err(|e| ApiError::internal(format!("序列化 dstjit.json 失败: {e}")))?
        );
        files::write_with_backup(&path, text.as_bytes())
            .map_err(|e| ApiError::internal(format!("写入 {} 失败: {e}", path.display())))?
    };
    // `tick_probe` 是 serve 自己消费的有效值：写盘成功后立即更新内存，
    // `/api/state.tick_probe` 无需重启 serve 即可反映，下一次 start 也按新值注入。
    if let Some(enabled) = tick_probe_update {
        state.tick.set_probe(enabled);
    }
    let restart_required = !written.is_empty();
    Ok(crate::serve::save_config::write_response(
        written,
        restart_required,
        vec![backup],
    ))
}

fn read_object(path: &Path) -> Result<(Option<Map<String, Value>>, bool), ApiError> {
    if !path.is_file() {
        return Ok((None, false));
    }
    let text = fs::read_to_string(path)
        .map_err(|e| ApiError::internal(format!("读取 {} 失败: {e}", path.display())))?;
    if text.trim().is_empty() {
        return Ok((None, true));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| ApiError::internal(format!("dstjit.json 非法: {e}")))?;
    let object = value
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::internal("dstjit.json 顶层不是对象"))?;
    Ok((Some(object), true))
}

fn default_json(state: &AppState, field: &UiField) -> Value {
    let lib = crate::util::ServerPaths::new(&state.dir).lib;
    ui_default(field, &state.dir, &state.saves_root, &lib)
}

fn validate(field: &UiField, value: &Value) -> Result<Value, ApiError> {
    match field.kind {
        UiKind::Bool => value
            .as_bool()
            .map(|value| json!(value))
            .ok_or_else(|| ApiError::bad_request(format!("{} 需要 bool", field.key))),
        UiKind::Int => {
            let number = value
                .as_i64()
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要整数", field.key)))?;
            if let Some((min, max)) = ui_int_range(field.key)
                && (number < min || number > max)
            {
                return Err(ApiError::bad_request(format!(
                    "{} 必须在 {min}–{max} 之间",
                    field.key
                )));
            }
            Ok(json!(number))
        }
        UiKind::Enum => {
            let text = value
                .as_str()
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要字符串", field.key)))?;
            let canonical = ui_enum_canonical(field, text).ok_or_else(|| {
                ApiError::bad_request(format!("{} 只能是 {}", field.key, field.options.join("|")))
            })?;
            Ok(json!(canonical))
        }
        UiKind::Str => {
            let text = value
                .as_str()
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要字符串", field.key)))?;
            if text.contains('\n') || text.contains('\r') {
                return Err(ApiError::bad_request(format!("{} 不能包含换行", field.key)));
            }
            if field.path {
                validate_path(field.key, text)?;
            }
            Ok(json!(text))
        }
        UiKind::Map => {
            let map = value
                .as_object()
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要对象", field.key)))?;
            let mut out = Map::new();
            for (from, to) in map {
                let to = to.as_str().ok_or_else(|| {
                    ApiError::bad_request(format!("{}[{from}] 需要字符串", field.key))
                })?;
                out.insert(from.clone(), json!(to));
            }
            Ok(Value::Object(out))
        }
    }
}

fn get_nested(object: &Map<String, Value>, key: &str) -> Option<Value> {
    let mut parts = key.split('.');
    let first = parts.next()?;
    let mut current = object.get(first)?;
    for part in parts {
        current = current.as_object()?.get(part)?;
    }
    Some(current.clone())
}

fn set_nested(object: &mut Map<String, Value>, key: &str, value: Value) {
    let mut parts = key.split('.');
    let Some(first) = parts.next() else {
        return;
    };
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        object.insert(first.to_string(), value);
        return;
    }
    let entry = object
        .entry(first.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let Some(mut current) = entry.as_object_mut() else {
        return;
    };
    for (index, part) in rest.iter().enumerate() {
        if index + 1 == rest.len() {
            current.insert((*part).to_string(), value);
            return;
        }
        let entry = current
            .entry((*part).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        let Some(child) = entry.as_object_mut() else {
            return;
        };
        current = child;
    }
}

fn validate_path(key: &str, text: &str) -> Result<(), ApiError> {
    if text.trim().is_empty() {
        return Err(ApiError::bad_request(format!("{key}: 路径为空")));
    }
    let path = resolve_ui_path(text);
    if !path.exists() {
        return Err(ApiError::bad_request(format!(
            "{key}: 路径不存在: {}",
            path.display()
        )));
    }
    Ok(())
}
