//! `dstjit.json` 配置表单 API（Web 独占入口）。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::serve::error::ApiError;
use crate::serve::files;
use crate::serve::ini::Kind;
use crate::serve::state::AppState;

struct ConfigField {
    key: &'static str,
    kind: Kind,
    default: &'static str,
    options: &'static [&'static str],
    label: &'static str,
    help: &'static str,
    path: bool,
    restart: bool,
}

const CONFIG_FIELDS: &[ConfigField] = &[
    ConfigField {
        key: "steamcmd",
        kind: Kind::Str,
        default: "",
        options: &[],
        label: "steamcmd 路径",
        help: "steamcmd 可执行文件",
        path: true,
        restart: true,
    },
    ConfigField {
        key: "server_dir",
        kind: Kind::Str,
        default: "",
        options: &[],
        label: "服务器目录",
        help: "DST 专服安装根目录",
        path: true,
        restart: true,
    },
    ConfigField {
        key: "saves_root",
        kind: Kind::Str,
        default: "",
        options: &[],
        label: "存档根目录",
        help: "包含 Cluster_* 的目录",
        path: true,
        restart: true,
    },
    ConfigField {
        key: "lua_vm_type",
        kind: Kind::Enum,
        default: "jit",
        options: &["jit", "puc"],
        label: "Lua VM",
        help: "jit（LuaJIT）或 puc（游戏自带 Lua 5.1）",
        path: false,
        restart: true,
    },
    ConfigField {
        key: "disable_jit_when_server",
        kind: Kind::Bool,
        default: "false",
        options: &[],
        label: "专服禁用 JIT",
        help: "专服模式下不使用 JIT",
        path: false,
        restart: true,
    },
    ConfigField {
        key: "disable_game_scripts_zip",
        kind: Kind::Bool,
        default: "false",
        options: &[],
        label: "禁用游戏 scripts.zip",
        help: "不使用游戏自带的 scripts.zip，改用独立脚本包",
        path: false,
        restart: true,
    },
    ConfigField {
        key: "fail_safe",
        kind: Kind::Enum,
        default: "run_game_and_log_error",
        options: &["run_game_and_log_error"],
        label: "失败策略",
        help: "启动检查失败时记录错误，并继续使用游戏自带 Lua 运行",
        path: false,
        restart: true,
    },
    ConfigField {
        key: "log_level",
        kind: Kind::Enum,
        default: "info",
        options: &["error", "warn", "info", "debug", "trace"],
        label: "日志级别",
        help: "日志详细程度（error/warn/info/debug/trace）",
        path: false,
        restart: true,
    },
    ConfigField {
        key: "signatures",
        kind: Kind::Str,
        default: "",
        options: &[],
        label: "启动校验数据",
        help: "启动校验数据文件路径（signatures_server.json）",
        path: true,
        restart: true,
    },
    ConfigField {
        key: "sentinel_dir",
        kind: Kind::Str,
        default: "",
        options: &[],
        label: "运行状态目录",
        help: "运行状态与崩溃标记文件所在目录",
        path: true,
        restart: true,
    },
    ConfigField {
        key: "relocations",
        kind: Kind::Map,
        default: "{}",
        options: &[],
        label: "Lua 文件映射",
        help: "文件名 → 文件名 的 Lua 文件替换表",
        path: false,
        restart: true,
    },
];

pub fn config_path(state: &AppState) -> PathBuf {
    crate::util::ServerPaths::new(&state.dir)
        .lib
        .join("dstjit.json")
}

pub fn schema(state: &AppState) -> Value {
    let fields: Vec<Value> = CONFIG_FIELDS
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
                "restart": field.restart,
                "danger": false,
                "path": field.path,
            });
            if let Some(object) = value.as_object_mut() {
                if field.kind == Kind::Enum {
                    object.insert("options".into(), json!(field.options));
                }
                if field.key == "lua_vm_type" {
                    object.insert("options".into(), json!(["jit", "puc", "game"]));
                }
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
    for field in CONFIG_FIELDS {
        let value = object
            .as_ref()
            .and_then(|object| object.get(field.key).cloned())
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
    let mut restart = false;
    for (key, value) in values {
        let field = CONFIG_FIELDS
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(&key))
            .ok_or_else(|| ApiError::bad_request(format!("未知配置键: {key}")))?;
        let value = validate(field, &value)?;
        object.insert(field.key.to_string(), value);
        written.push(field.key.to_string());
        restart |= field.restart;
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
    Ok(json!({
        "written": written,
        "restart_required": restart,
        "backup": backup.map(|path| path.to_string_lossy().into_owned()),
    }))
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

fn default_json(state: &AppState, field: &ConfigField) -> Value {
    let lib = crate::util::ServerPaths::new(&state.dir).lib;
    match field.key {
        "server_dir" => json!(state.dir.to_string_lossy()),
        "saves_root" => json!(state.saves_root.to_string_lossy()),
        "signatures" => json!(lib.join("signatures_server.json").to_string_lossy()),
        "sentinel_dir" => json!(lib.to_string_lossy()),
        _ => match field.kind {
            Kind::Bool => json!(field.default.eq_ignore_ascii_case("true")),
            Kind::Map => json!({}),
            _ => json!(field.default),
        },
    }
}

fn validate(field: &ConfigField, value: &Value) -> Result<Value, ApiError> {
    match field.kind {
        Kind::Bool => value
            .as_bool()
            .map(|value| json!(value))
            .ok_or_else(|| ApiError::bad_request(format!("{} 需要 bool", field.key))),
        Kind::Enum => {
            let text = value
                .as_str()
                .ok_or_else(|| ApiError::bad_request(format!("{} 需要字符串", field.key)))?;
            let accepted = field
                .options
                .iter()
                .any(|option| option.eq_ignore_ascii_case(text))
                || (field.key == "lua_vm_type" && text.eq_ignore_ascii_case("game"));
            if !accepted {
                return Err(ApiError::bad_request(format!(
                    "{} 只能是 {}",
                    field.key,
                    field.options.join("|")
                )));
            }
            Ok(json!(text.to_ascii_lowercase()))
        }
        Kind::Str => {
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
        Kind::Map => {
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
        Kind::Int | Kind::Float => Err(ApiError::bad_request(format!(
            "{} 不支持数字类型",
            field.key
        ))),
    }
}

fn validate_path(key: &str, text: &str) -> Result<(), ApiError> {
    if text.trim().is_empty() {
        return Err(ApiError::bad_request(format!("{key}: 路径为空")));
    }
    let path = crate::util::absolutize(Path::new(text));
    if !path.exists() {
        return Err(ApiError::bad_request(format!(
            "{key}: 路径不存在: {}",
            path.display()
        )));
    }
    Ok(())
}
