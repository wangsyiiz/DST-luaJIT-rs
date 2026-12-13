//! 存档表单的「模组」tab：读取 modinfo 配置项，保真写 modoverrides。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::mod_cmd;
use crate::serve::error::ApiError;
use crate::serve::files;
use crate::serve::lua_value::{self, LuaKey, LuaTable, LuaValue, Scan};
use crate::serve::mod_icons;
use crate::serve::mod_meta;
use crate::serve::saves;
use crate::serve::state::AppState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionKind {
    Number,
    String,
    Boolean,
    Select,
    Multi,
}

impl OptionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::String => "string",
            Self::Boolean => "boolean",
            Self::Select => "select",
            Self::Multi => "multi",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OptionSpec {
    key: String,
    label: String,
    default: Value,
    kind: OptionKind,
    /// 校验用：options 里的实际取值。
    options: Vec<Value>,
    /// 前端展示用：无描述时是标量，有 description 时是 `{value,label}`。
    choices: Vec<Value>,
    range: Option<(f64, f64)>,
}

impl OptionSpec {
    pub(crate) fn to_json(&self) -> Value {
        let mut value = json!({
            "key": self.key,
            "label": self.label,
            "default": self.default,
            "type": self.kind.as_str(),
            "options": self.choices,
        });
        if let Some((min, max)) = self.range
            && let Some(object) = value.as_object_mut()
        {
            object.insert(
                "range".into(),
                json!({ "min": json_number(min), "max": json_number(max) }),
            );
        }
        value
    }
}

fn json_number(value: f64) -> Value {
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        return Value::from(value as i64);
    }
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn override_id(key: Option<&LuaKey>) -> Option<String> {
    match key? {
        LuaKey::Name(name) => Some(name.clone()),
        LuaKey::Value(LuaValue::String(name)) => Some(name.clone()),
        LuaKey::Value(LuaValue::Number(number)) if number.fract() == 0.0 => {
            Some(format!("{number:.0}"))
        }
        _ => None,
    }
}

fn override_ids(table: &LuaTable) -> Vec<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for entry in &table.entries {
        if let Some(id) = override_id(entry.key.as_ref()) {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

fn resolve_mod_dir(mods_dir: &Path, id: &str) -> PathBuf {
    let direct = mods_dir.join(id);
    if direct.join("modinfo.lua").is_file() {
        return direct;
    }
    if let Ok(numeric) = mod_cmd::parse_modid(id) {
        let normalized = mods_dir.join(numeric);
        if normalized.join("modinfo.lua").is_file() {
            return normalized;
        }
    }
    direct
}

#[derive(PartialEq)]
struct ModState {
    enabled: bool,
    options: Value,
}

fn mod_state(table: &LuaTable, id: &str) -> ModState {
    let entry = table.get(id).and_then(LuaValue::as_table);
    let enabled = entry
        .and_then(|table| table.get("enabled"))
        .and_then(LuaValue::as_bool)
        .unwrap_or(false);
    let options = entry
        .and_then(|table| table.get("configuration_options"))
        .and_then(LuaValue::as_table)
        .map(LuaTable::to_json)
        .unwrap_or_else(|| json!({}));
    ModState { enabled, options }
}

pub fn list(state: &AppState, cluster: &str) -> Result<Value, ApiError> {
    let root = saves::save_dir(state, cluster)?;
    let shards = crate::cluster::discover_shards(&root).map_err(ApiError::from)?;
    let shard_names: Vec<String> = shards.iter().map(|shard| shard.name.clone()).collect();
    if shards.is_empty() {
        return Ok(json!({
            "cluster": cluster,
            "shards": [],
            "mods": [],
            "inconsistent": false,
            "inconsistent_shards": [],
            "warnings": [],
        }));
    }
    let master = shards
        .iter()
        .find(|shard| shard.is_master)
        .unwrap_or(&shards[0]);
    let master_overrides = read_overrides(&master.dir);
    let mut warnings = Vec::new();
    if let Err(err) = &master_overrides {
        warnings.push(format!("{} modoverrides.lua: {err}", master.name));
    }
    let master_table = master_overrides.unwrap_or_default();
    let master_ids = override_ids(&master_table);

    let mut shard_tables: Vec<(String, Result<LuaTable, String>)> = Vec::new();
    for shard in &shards {
        let table = if shard.name == master.name {
            Ok(master_table.clone())
        } else {
            read_overrides(&shard.dir).map_err(|err| err.to_string())
        };
        if let Err(err) = &table {
            warnings.push(format!("{} modoverrides.lua: {err}", shard.name));
        }
        shard_tables.push((shard.name.clone(), table));
    }

    let mut inconsistent_shards: BTreeSet<String> = BTreeSet::new();
    for (name, table) in &shard_tables {
        let Ok(table) = table else {
            inconsistent_shards.insert(name.clone());
            continue;
        };
        for id in override_ids(table) {
            if !master_ids.contains(&id) {
                inconsistent_shards.insert(name.clone());
                warnings.push(format!("{name} 多出模组 {id}"));
            }
        }
    }

    let mods_dir = state.dir.join("mods");
    let install_dir = state.dir.clone();
    let locale = mod_meta::locale_from_cluster_dir(Some(&root));
    let mut mods = Vec::new();
    for id in master_ids {
        let mod_dir = resolve_mod_dir(&mods_dir, &id);
        let installed = mod_dir.join("modinfo.lua").is_file();
        let state = mod_state(&master_table, &id);
        let current = master_table
            .get(&id)
            .and_then(LuaValue::as_table)
            .and_then(|table| table.get("configuration_options"))
            .and_then(LuaValue::as_table);
        let mut values = match current.map(LuaTable::to_json) {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let mut name = Value::Null;
        let mut options = Vec::new();
        if installed {
            match mod_meta::query(&install_dir, &id, &locale) {
                Ok(metadata) if metadata.ok => {
                    name = json!(metadata.name);
                    let specs = parse_options_json(&metadata.configuration_options)
                        .map_err(|error| format!("mod {id}: {error}"));
                    match specs {
                        Ok(specs) => {
                            for spec in &specs {
                                if !values.contains_key(&spec.key) {
                                    values.insert(spec.key.clone(), spec.default.clone());
                                }
                            }
                            options = specs.iter().map(OptionSpec::to_json).collect();
                        }
                        Err(error) => warnings.push(error),
                    }
                }
                Ok(metadata) => warnings.push(format!(
                    "mod {id}: {}",
                    metadata
                        .error
                        .unwrap_or_else(|| "mod info 失败".to_string())
                )),
                Err(error) => {
                    warnings.push(format!("mod {id}: {}", error.message));
                }
            }
        }

        let master_state = &state;
        let mut mismatch = Vec::new();
        for (shard_name, table) in &shard_tables {
            if shard_name == &master.name {
                continue;
            }
            let same = table
                .as_ref()
                .is_ok_and(|table| mod_state(table, &id) == *master_state);
            if !same {
                mismatch.push(shard_name.clone());
                inconsistent_shards.insert(shard_name.clone());
            }
        }
        let icon_url = mod_icons::icon_url(&mods_dir, &id);
        let mut entry = json!({
            "id": id,
            "name": name,
            "enabled": state.enabled,
            "installed": installed,
            "icon_url": icon_url,
            "options": options,
            "values": values,
        });
        if !mismatch.is_empty()
            && let Some(object) = entry.as_object_mut()
        {
            object.insert("mismatch".into(), json!(mismatch));
        }
        mods.push(entry);
    }

    Ok(json!({
        "cluster": cluster,
        "shards": shard_names,
        "mods": mods,
        "inconsistent": !inconsistent_shards.is_empty(),
        "inconsistent_shards": inconsistent_shards.into_iter().collect::<Vec<_>>(),
        "warnings": warnings,
    }))
}

pub fn update(state: &AppState, cluster: &str, id: &str, body: &Value) -> Result<Value, ApiError> {
    let raw_id = id.trim();
    mod_cmd::parse_modid(raw_id).map_err(|_| ApiError::bad_request("非法 mod id"))?;
    let root = saves::save_dir(state, cluster)?;
    let shards = crate::cluster::discover_shards(&root).map_err(ApiError::from)?;
    if shards.is_empty() {
        return Err(ApiError::not_found("存档没有 shard"));
    }
    let mod_dir = resolve_mod_dir(&state.dir.join("mods"), raw_id);
    let installed = mod_dir.join("modinfo.lua").is_file();

    let enabled = match body.get("enabled") {
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err(ApiError::bad_request("enabled 必须是 bool")),
        None => None,
    };
    let options = match body.get("options") {
        Some(Value::Object(options)) => Some(options.clone()),
        Some(_) => return Err(ApiError::bad_request("options 必须是对象")),
        None => None,
    };
    if enabled.is_none() && options.is_none() {
        return Err(ApiError::bad_request("至少需要 enabled 或 options"));
    }
    if options.is_some() && !installed {
        return Err(ApiError::bad_request("模组未下载，不能修改 options"));
    }
    let locale = mod_meta::locale_from_cluster_dir(Some(&root));
    let mut branch_keys: BTreeSet<String> = BTreeSet::new();
    if let Some(options) = &options {
        let metadata = mod_meta::query(&state.dir, raw_id, &locale)?;
        if !metadata.ok {
            return Err(ApiError::bad_request(format!(
                "modinfo.lua 解析失败: {}",
                metadata
                    .error
                    .unwrap_or_else(|| "mod info 失败".to_string())
            )));
        }
        let specs = parse_options_json(&metadata.configuration_options)
            .map_err(|err| ApiError::bad_request(format!("modinfo.lua 解析失败: {err}")))?;
        branch_keys.extend(specs.iter().map(|spec| spec.key.clone()));
        validate_options(&specs, options)?;
    }

    let mut ignored_keys: BTreeSet<String> = BTreeSet::new();
    if !branch_keys.is_empty() {
        for shard in &shards {
            if let Some(current) = current_options(&shard.dir, raw_id) {
                for key in current.keys() {
                    if !branch_keys.contains(key) {
                        ignored_keys.insert(key.clone());
                    }
                }
            }
        }
    }

    let mut written = Vec::new();
    if enabled.is_some() {
        written.push("enabled".to_string());
    }
    if let Some(options) = &options {
        written.extend(options.keys().map(|key| format!("options.{key}")));
    }

    let shard_names: Vec<String> = shards.iter().map(|shard| shard.name.clone()).collect();
    let mut backups = Vec::new();
    let mut errors = Vec::new();
    for shard in &shards {
        let path = shard.dir.join("modoverrides.lua");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                errors.push(json!({
                    "shard": shard.name,
                    "error": format!("读取 {} 失败: {err}", path.display()),
                }));
                continue;
            }
        };
        let mut merged_options = options.clone();
        if let Some(provided) = &options {
            let mut merged = current_options(&shard.dir, raw_id).unwrap_or_default();
            for (key, value) in provided {
                merged.insert(key.clone(), value.clone());
            }
            merged_options = Some(merged);
        }
        let output = match apply(&text, raw_id, enabled, merged_options.as_ref()) {
            Ok(output) => output,
            Err(err) => {
                errors.push(json!({ "shard": shard.name, "error": err }));
                continue;
            }
        };
        match files::write_with_backup(&path, output.as_bytes()) {
            Ok(backup) => {
                if let Some(backup) = backup {
                    backups.push(backup.to_string_lossy().into_owned());
                }
            }
            Err(err) => errors.push(json!({
                "shard": shard.name,
                "error": format!("写入 {} 失败: {err}", path.display()),
            })),
        }
    }

    Ok(json!({
        "ok": errors.is_empty(),
        "written": written,
        "shards": shard_names,
        "restart_required": true,
        "backups": backups,
        "errors": errors,
        "ignored_keys": ignored_keys.into_iter().collect::<Vec<_>>(),
    }))
}

pub(crate) fn parse_options_json(value: &Value) -> Result<Vec<OptionSpec>, String> {
    let entries: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) if map.is_empty() => Vec::new(),
        Value::Object(map) => map.values().collect(),
        Value::Null => Vec::new(),
        _ => return Err("configuration_options 不是表".to_string()),
    };
    let mut specs = Vec::new();
    for entry in entries {
        let Some(option) = entry.as_object() else {
            return Err("configuration_options 元素不是表".to_string());
        };
        let key = option
            .get("name")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| "configuration_options 元素缺 name".to_string())?
            .to_string();
        let label = option
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(&key)
            .to_string();
        let (options, choices) = match option.get("options") {
            Some(Value::Array(items)) => option_values(items),
            Some(Value::Null) | None => (Vec::new(), Vec::new()),
            Some(_) => return Err(format!("{key}.options 不是表")),
        };
        let default = option
            .get("default")
            .map(normalize_default)
            .unwrap_or_else(|| options.first().cloned().unwrap_or(Value::Null));
        let kind = option_kind_json(option, &default, &options);
        let range = if kind == OptionKind::Number {
            explicit_range_json(option).or_else(|| numeric_range(&options))
        } else {
            None
        };
        specs.push(OptionSpec {
            key,
            label,
            default,
            kind,
            options,
            choices,
            range,
        });
    }
    Ok(specs)
}

/// 官方格式 `{description=..., data=...}` 与旧的 `{description=..., value=...}`
/// 都映射到实际取值；有 description 时同时给前端 label。
fn option_values(items: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let mut values = Vec::new();
    let mut choices = Vec::new();
    for item in items {
        let (value, description) = match item {
            Value::Object(object) => {
                let value = object
                    .get("data")
                    .or_else(|| object.get("value"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let description = object
                    .get("description")
                    .or_else(|| object.get("label"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                (value, description)
            }
            value => (value.clone(), None),
        };
        let choice = match description {
            Some(label) if !label.is_empty() => json!({ "value": value, "label": label }),
            _ => value.clone(),
        };
        values.push(value);
        choices.push(choice);
    }
    (values, choices)
}

fn normalize_default(value: &Value) -> Value {
    match value {
        Value::Object(object) => object
            .get("data")
            .or_else(|| object.get("value"))
            .cloned()
            .unwrap_or(Value::Null),
        Value::Array(items) => Value::Array(items.iter().map(normalize_default).collect()),
        value => value.clone(),
    }
}

fn option_kind_json(option: &Map<String, Value>, default: &Value, options: &[Value]) -> OptionKind {
    if option
        .get("multi")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return OptionKind::Multi;
    }
    if let Some(name) = option.get("type").and_then(Value::as_str) {
        match name {
            "number" | "int" | "float" => return OptionKind::Number,
            "string" => return OptionKind::String,
            "boolean" | "bool" => return OptionKind::Boolean,
            "select" | "enum" => return OptionKind::Select,
            "multi" | "multiselect" => return OptionKind::Multi,
            _ => {}
        }
    }
    if default.is_array() || default.is_object() {
        return OptionKind::Multi;
    }
    if !options.is_empty() {
        if options.iter().all(Value::is_boolean) {
            return OptionKind::Boolean;
        }
        if options.iter().all(Value::is_number) {
            return OptionKind::Number;
        }
        if options.iter().all(Value::is_string) {
            return OptionKind::Select;
        }
    }
    match default {
        Value::Bool(_) => OptionKind::Boolean,
        Value::Number(_) => OptionKind::Number,
        Value::String(_) => OptionKind::String,
        Value::Array(_) | Value::Object(_) => OptionKind::Multi,
        _ => OptionKind::String,
    }
}

fn explicit_range_json(option: &Map<String, Value>) -> Option<(f64, f64)> {
    if let Some(table) = option.get("range").and_then(Value::as_object) {
        let min = table.get("min").and_then(Value::as_f64)?;
        let max = table.get("max").and_then(Value::as_f64)?;
        return Some((min, max));
    }
    let min = option.get("min").and_then(Value::as_f64)?;
    let max = option.get("max").and_then(Value::as_f64)?;
    Some((min, max))
}

fn numeric_range(options: &[Value]) -> Option<(f64, f64)> {
    let mut iter = options.iter().filter_map(Value::as_f64);
    let first = iter.next()?;
    let mut min = first;
    let mut max = first;
    for value in iter {
        min = min.min(value);
        max = max.max(value);
    }
    Some((min, max))
}

fn validate_options(specs: &[OptionSpec], options: &Map<String, Value>) -> Result<(), ApiError> {
    for (key, value) in options {
        let spec = specs.iter().find(|spec| &spec.key == key).ok_or_else(|| {
            ApiError::bad_request(format!("未知 option key: {key}（该 key 不在当前语言分支）"))
        })?;
        validate_value(spec, value)?;
    }
    Ok(())
}

fn validate_value(spec: &OptionSpec, value: &Value) -> Result<(), ApiError> {
    let invalid = || {
        ApiError::bad_request(format!(
            "option {} 类型不符（需要 {}）",
            spec.key,
            spec.kind.as_str()
        ))
    };
    match spec.kind {
        OptionKind::Boolean => {
            if !value.is_boolean() {
                return Err(invalid());
            }
        }
        OptionKind::Number => {
            let Some(number) = value.as_f64() else {
                return Err(invalid());
            };
            if !number.is_finite() {
                return Err(invalid());
            }
            if let Some((min, max)) = spec.range
                && (number < min || number > max)
            {
                return Err(ApiError::bad_request(format!(
                    "option {} 超出范围 [{min}, {max}]: {number}",
                    spec.key
                )));
            }
        }
        OptionKind::String => {
            if !value.is_string() {
                return Err(invalid());
            }
        }
        OptionKind::Select => {
            if !value.is_string() {
                return Err(invalid());
            }
            if !spec.options.is_empty() && !spec.options.contains(value) {
                return Err(ApiError::bad_request(format!(
                    "option {} 不在 options 列表中: {value}",
                    spec.key
                )));
            }
        }
        OptionKind::Multi => {
            let Some(items) = value.as_array() else {
                return Err(invalid());
            };
            for item in items {
                if !(item.is_string() || item.is_number() || item.is_boolean()) {
                    return Err(invalid());
                }
                if !spec.options.is_empty() && !spec.options.contains(item) {
                    return Err(ApiError::bad_request(format!(
                        "option {} 含不在 options 列表中的值: {item}",
                        spec.key
                    )));
                }
            }
        }
    }
    Ok(())
}

fn read_overrides(shard_dir: &Path) -> Result<LuaTable, lua_value::LuaError> {
    let text = match fs::read_to_string(shard_dir.join("modoverrides.lua")) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LuaTable::default());
        }
        Err(err) => {
            return Err(lua_value::LuaError {
                message: format!("读取失败: {err}"),
            });
        }
    };
    lua_value::parse_return_table(&text)
}

fn current_options(shard_dir: &Path, id: &str) -> Option<Map<String, Value>> {
    let table = read_overrides(shard_dir).ok()?;
    let options = table
        .get(id)
        .and_then(LuaValue::as_table)?
        .get("configuration_options")
        .and_then(LuaValue::as_table)?;
    match options.to_json() {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn apply(
    text: &str,
    id: &str,
    enabled: Option<bool>,
    options: Option<&Map<String, Value>>,
) -> Result<String, String> {
    if text.trim().is_empty() {
        let mut entry = format!("return {{\n  [\"{id}\"] = {{");
        entry.push_str(&render_fields(enabled, options));
        entry.push_str("},\n}\n");
        return Ok(entry);
    }

    let scan = Scan::new(text).map_err(|err| format!("modoverrides.lua 解析失败: {err}"))?;
    let Some((open, close)) = scan.string_keyed_table(id) else {
        let Some(table_close) = scan.table_close() else {
            return Err("modoverrides.lua 没有 return 表".into());
        };
        let entry = format!("  [\"{id}\"] = {{{}}},\n", render_fields(enabled, options));
        let before = &text[..table_close];
        let trimmed = before.trim_end();
        let needs_comma = !trimmed.ends_with('{') && !trimmed.ends_with(',');
        let mut output = String::with_capacity(text.len() + entry.len() + 4);
        output.push_str(before);
        if needs_comma {
            output.push(',');
        }
        if !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&entry);
        output.push_str(&text[table_close..]);
        return Ok(output);
    };

    let mut patches: Vec<(usize, usize, String)> = Vec::new();
    if let Some(value) = enabled {
        match scan.field_value(open, close, "enabled") {
            Some((start, end)) => {
                patches.push((start, end, if value { "true" } else { "false" }.to_string()));
            }
            None => patches.push((open + 1, open + 1, format!(" enabled = {value},"))),
        }
    }
    if let Some(options) = options {
        let rendered = render_options(options);
        match scan.field_value(open, close, "configuration_options") {
            Some((start, end)) => patches.push((start, end, rendered)),
            None => patches.push((
                open + 1,
                open + 1,
                format!(" configuration_options = {rendered},"),
            )),
        }
    }
    patches.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.cmp(&left.1)));
    let mut output = text.to_string();
    for (start, end, replacement) in patches {
        output.replace_range(start..end, &replacement);
    }
    Ok(output)
}

fn render_fields(enabled: Option<bool>, options: Option<&Map<String, Value>>) -> String {
    let mut fields = Vec::new();
    if let Some(enabled) = enabled {
        fields.push(format!("enabled = {enabled}"));
    }
    if let Some(options) = options {
        fields.push(format!(
            "configuration_options = {}",
            render_options(options)
        ));
    }
    if fields.is_empty() {
        String::new()
    } else {
        format!(" {} ", fields.join(", "))
    }
}

fn render_options(options: &Map<String, Value>) -> String {
    let fields: Vec<String> = options
        .iter()
        .map(|(key, value)| format!("{} = {}", lua_key(key), render_value(value)))
        .collect();
    format!("{{ {} }}", fields.join(", "))
}

fn lua_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        key.to_string()
    } else {
        format!("[{}]", lua_string(key))
    }
}

fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\{:03}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn render_value(value: &Value) -> String {
    match value {
        Value::Null => "nil".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => lua_string(text),
        Value::Array(items) => format!(
            "{{ {} }}",
            items
                .iter()
                .map(render_value)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(object) => render_options(object),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn update_preserves_comments_and_other_mods() {
        let text = "-- keep header\nreturn {\n  -- first\n  [\"1\"] = { enabled = true, configuration_options = { x = 1 } },\n  [\"2\"] = { enabled = false, unknown = { nested = 1 } }, -- tail\n}\n";
        let mut options = Map::new();
        options.insert("x".into(), json!(2));
        let output = apply(text, "1", Some(false), Some(&options)).unwrap();
        assert!(output.starts_with("-- keep header\n"));
        assert!(output.contains("-- first\n"));
        assert!(output.contains("unknown = { nested = 1 }"));
        assert!(output.contains("-- tail"));
        assert!(output.contains("enabled = false"));
        assert!(output.contains("configuration_options = { x = 2 }"));
        assert!(!output.contains("x = 1"));
    }

    #[test]
    fn inserts_missing_fields_and_mod_entries() {
        let text = "return {\n  [\"1\"] = { configuration_options = { x = 1 } },\n}\n";
        let output = apply(text, "1", Some(false), None).unwrap();
        assert!(output.contains("enabled = false"));
        assert!(output.contains("configuration_options = { x = 1 }"));

        let mut options = Map::new();
        options.insert("x".into(), json!(3));
        let output = apply(text, "9", Some(true), Some(&options)).unwrap();
        assert!(output.contains("[\"9\"] = { enabled = true, configuration_options = { x = 3 } }"));
        assert!(output.contains("},\n  [\"9\"]"), "{output}");
    }

    #[test]
    fn creates_file_from_empty_text() {
        let mut options = Map::new();
        options.insert("x".into(), json!(1));
        let output = apply("", "7", Some(true), Some(&options)).unwrap();
        assert!(output.contains("[\"7\"]"));
        assert!(output.contains("enabled = true"));
        assert!(output.contains("configuration_options = { x = 1 }"));
    }
}
