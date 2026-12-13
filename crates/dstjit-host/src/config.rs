//! `dstjit.json` 配置：读取顺序写死为
//! `DSTJIT_CONFIG` > 可执行同目录 `dstjit.json` > 内置默认。
//!
//! 坏 JSON / 缺字段 / 非法值一律回退默认并返回原因；调用方写一行 ERROR 日志，
//! 但不阻止启动。`sentinel_dir` 在这里解析成绝对路径，避免进程随后 chdir 后漂移。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use dstjit_common::{FailSafePolicy, GameLuaType};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub lua_vm_type: GameLuaType,
    pub disable_jit_when_server: bool,
    /// 把 `DEV=databundles/scripts.zip` 原地改成 `script1.zip`（默认关）。
    pub disable_game_scripts_zip: bool,
    /// 开启 host 侧每 tick 耗时探针（`DSTJIT_TICK_PROBE=1`）。
    pub tick_probe: bool,
    /// `serve` 的 `/api/doctor` 结果缓存秒数（0 = 不缓存）。
    pub doctor_cache_s: u64,
    /// `require`/`kleiloadlua` 一层文件名重定向（默认空；S3）。
    pub relocations: BTreeMap<String, String>,
    pub fail_safe: FailSafePolicy,
    pub log_level: String,
    pub signatures: Option<PathBuf>,
    pub sentinel_dir: PathBuf,
    /// 模组下载/更新队列参数（`dstjit.json` 的 `mods_queue` 段）。
    pub mods_queue: ModsQueueConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModsQueueConfig {
    /// 同时进行的下载/更新任务数（1..=4）。
    pub max_parallel: u32,
    /// 失败/超时后的额外重试次数（0..=3）。
    pub retry: u32,
    /// 两次进度事件之间允许的最长静默秒数。
    pub idle_timeout_s: u64,
    /// 单任务总时长上限（0 = 不限）。
    pub max_duration_s: u64,
    /// 取任务顺序：fifo | lifo。
    pub order: String,
    /// update 是否交给 `dstjit mod update`（带 validate）。
    pub validate_on_update: bool,
    /// 待办队列是否落盘。
    pub persist: bool,
    /// 失败后是否保留 staging 现场。
    pub keep_failed_staging: bool,
}

impl Default for ModsQueueConfig {
    fn default() -> Self {
        Self {
            max_parallel: 1,
            retry: 1,
            idle_timeout_s: 300,
            max_duration_s: 3600,
            order: "fifo".into(),
            validate_on_update: true,
            persist: true,
            keep_failed_staging: true,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lua_vm_type: GameLuaType::Jit,
            disable_jit_when_server: true,
            disable_game_scripts_zip: false,
            tick_probe: true,
            doctor_cache_s: 10,
            relocations: BTreeMap::new(),
            fail_safe: FailSafePolicy::RunGameAndLogError,
            log_level: "info".into(),
            signatures: None,
            sentinel_dir: PathBuf::from("./unsafedata"),
            mods_queue: ModsQueueConfig::default(),
        }
    }
}

impl Config {
    /// 最终生效值回显（日志用）。
    pub fn effective_line(&self) -> String {
        let signatures = self
            .signatures
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-".into());
        format!(
            "config: lua_vm_type={} disable_jit_when_server={} disable_game_scripts_zip={} tick_probe={} relocations={} fail_safe={} sentinel_dir={} log_level={} signatures={signatures} mods_queue={}/{}",
            self.lua_vm_type.as_str(),
            self.disable_jit_when_server,
            self.disable_game_scripts_zip,
            self.tick_probe,
            self.relocations.len(),
            fail_safe_str(self.fail_safe),
            self.sentinel_dir.display(),
            self.log_level,
            self.mods_queue.max_parallel,
            self.mods_queue.retry,
        )
    }

    pub fn sentinel_path(&self) -> PathBuf {
        self.sentinel_dir.join("dstjit.alive")
    }
}

pub struct Loaded {
    pub config: Config,
    pub errors: Vec<String>,
}

/// 启动期 VM 覆盖：`DSTJIT_LUA_VM=jit|puc` 优先于 `dstjit.json`。
pub const VM_ENV: &str = "DSTJIT_LUA_VM";

/// 按固定顺序加载配置；不会因为配置问题失败。
pub fn load() -> Loaded {
    let mut loaded = load_file();
    apply_vm_env(&mut loaded);
    loaded
}

fn load_file() -> Loaded {
    load_path_from(config_source())
}

/// 读取指定 `dstjit.json`；文件不存在时返回默认值。供 serve 在启动前读取开关。
pub fn load_path(path: &Path) -> Loaded {
    load_path_from(path.is_file().then(|| path.to_path_buf()))
}

fn load_path_from(source: Option<PathBuf>) -> Loaded {
    match source {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(text) => parse_text(&text, &path),
            Err(e) => {
                let mut loaded = Loaded {
                    config: Config::default(),
                    errors: Vec::new(),
                };
                loaded
                    .errors
                    .push(format!("cannot read {}: {e}", path.display()));
                resolve(&mut loaded.config);
                loaded
            }
        },
        None => {
            let mut config = Config::default();
            resolve(&mut config);
            Loaded {
                config,
                errors: Vec::new(),
            }
        }
    }
}

fn apply_vm_env(loaded: &mut Loaded) {
    let Some(raw) = std::env::var_os(VM_ENV) else {
        return;
    };
    let raw = raw.to_string_lossy();
    if let Err(e) = apply_vm_override(&mut loaded.config, &raw) {
        loaded.errors.push(e);
    }
}

/// 纯函数：把 `DSTJIT_LUA_VM` 的值写到配置上；非法值返回原因且不改配置。
pub fn apply_vm_override(config: &mut Config, raw: &str) -> Result<(), String> {
    match GameLuaType::parse(raw) {
        Some(vm) => {
            config.lua_vm_type = vm;
            Ok(())
        }
        None => Err(format!("invalid {VM_ENV}={raw:?} (expected jit|puc|game)")),
    }
}

fn config_source() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DSTJIT_CONFIG") {
        return Some(absolutize(PathBuf::from(path)));
    }
    let exe = std::fs::read_link("/proc/self/exe")
        .or_else(|_| std::env::current_exe())
        .ok()?;
    let path = exe.parent()?.join("dstjit.json");
    path.exists().then_some(path)
}

fn parse_text(text: &str, path: &Path) -> Loaded {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(e) => {
            let mut loaded = Loaded {
                config: Config::default(),
                errors: vec![format!("invalid JSON {}: {e}", path.display())],
            };
            resolve(&mut loaded.config);
            return loaded;
        }
    };
    let Some(object) = value.as_object() else {
        let mut loaded = Loaded {
            config: Config::default(),
            errors: vec![format!("top-level is not an object: {}", path.display())],
        };
        resolve(&mut loaded.config);
        return loaded;
    };

    let mut config = Config::default();
    let mut errors = Vec::new();

    match object.get("lua_vm_type") {
        None => errors.push("missing lua_vm_type".into()),
        Some(Value::String(s)) => match GameLuaType::parse(s) {
            Some(vm) => config.lua_vm_type = vm,
            None => errors.push(format!("invalid lua_vm_type={s:?} (expected jit|game)")),
        },
        Some(other) => errors.push(format!(
            "invalid lua_vm_type={other} (expected string jit|game)"
        )),
    }

    match object.get("disable_jit_when_server") {
        None => errors.push("missing disable_jit_when_server".into()),
        Some(Value::Bool(value)) => config.disable_jit_when_server = *value,
        Some(other) => errors.push(format!(
            "invalid disable_jit_when_server={other} (expected bool)"
        )),
    }

    // 可选键：缺省为 false（不记 error，兼容旧配置）。
    match object.get("disable_game_scripts_zip") {
        None => {}
        Some(Value::Bool(value)) => config.disable_game_scripts_zip = *value,
        Some(other) => errors.push(format!(
            "invalid disable_game_scripts_zip={other} (expected bool)"
        )),
    }

    // 可选键：缺省为 true（不记 error，兼容旧配置）。
    match object.get("tick_probe") {
        None => {}
        Some(Value::Bool(value)) => config.tick_probe = *value,
        Some(other) => errors.push(format!("invalid tick_probe={other} (expected bool)")),
    }

    // 可选键：缺省 10 秒，兼容旧配置。
    match object.get("doctor_cache_s") {
        None => {}
        Some(Value::Number(value)) => match value.as_u64() {
            Some(seconds) => config.doctor_cache_s = seconds,
            None => errors.push(format!(
                "invalid doctor_cache_s={value} (expected non-negative integer)"
            )),
        },
        Some(other) => errors.push(format!(
            "invalid doctor_cache_s={other} (expected non-negative integer)"
        )),
    }

    // 可选键：缺省为空；只接受 string→string 的一层映射。
    match object.get("relocations") {
        None => {}
        Some(Value::Object(map)) => {
            for (from, to) in map {
                match to {
                    Value::String(to) => {
                        config.relocations.insert(from.clone(), to.clone());
                    }
                    other => errors.push(format!(
                        "invalid relocations[{from:?}]={other} (expected string)"
                    )),
                }
            }
        }
        Some(other) => errors.push(format!("invalid relocations={other} (expected object)")),
    }

    match object.get("fail_safe") {
        None => errors.push("missing fail_safe".into()),
        Some(Value::String(s)) if s == "run_game_and_log_error" || s == "RunGameAndLogError" => {}
        Some(Value::String(s)) => errors.push(format!(
            "invalid fail_safe={s:?} (expected run_game_and_log_error)"
        )),
        Some(other) => errors.push(format!(
            "invalid fail_safe={other} (expected string run_game_and_log_error)"
        )),
    }

    match object.get("log_level") {
        None => errors.push("missing log_level".into()),
        Some(Value::String(s)) if !s.trim().is_empty() => config.log_level = s.clone(),
        Some(other) => errors.push(format!(
            "invalid log_level={other} (expected non-empty string)"
        )),
    }

    match object.get("signatures") {
        None => errors.push("missing signatures".into()),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            config.signatures = Some(PathBuf::from(s));
        }
        Some(other) => errors.push(format!("invalid signatures={other} (expected path string)")),
    }

    match object.get("sentinel_dir") {
        None => errors.push("missing sentinel_dir".into()),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            config.sentinel_dir = PathBuf::from(s);
        }
        Some(other) => errors.push(format!(
            "invalid sentinel_dir={other} (expected non-empty path string)"
        )),
    }

    // 可选段：缺省用内置默认值，兼容旧配置。
    match object.get("mods_queue") {
        None => {}
        Some(Value::Object(map)) => parse_mods_queue(map, &mut config.mods_queue, &mut errors),
        Some(other) => errors.push(format!("invalid mods_queue={other} (expected object)")),
    }

    resolve(&mut config);
    Loaded { config, errors }
}

fn parse_mods_queue(
    map: &serde_json::Map<String, Value>,
    queue: &mut ModsQueueConfig,
    errors: &mut Vec<String>,
) {
    if let Some(value) = map.get("max_parallel") {
        match value.as_u64() {
            Some(raw) if (1..=4).contains(&raw) => queue.max_parallel = raw as u32,
            _ => errors.push(format!(
                "invalid mods_queue.max_parallel={value} (expected integer 1..=4)"
            )),
        }
    }
    if let Some(value) = map.get("retry") {
        match value.as_u64() {
            Some(raw) if raw <= 3 => queue.retry = raw as u32,
            _ => errors.push(format!(
                "invalid mods_queue.retry={value} (expected integer 0..=3)"
            )),
        }
    }
    if let Some(value) = map.get("idle_timeout_s") {
        match value.as_u64() {
            Some(raw) if raw >= 1 => queue.idle_timeout_s = raw,
            _ => errors.push(format!(
                "invalid mods_queue.idle_timeout_s={value} (expected integer >= 1)"
            )),
        }
    }
    if let Some(value) = map.get("max_duration_s") {
        match value.as_u64() {
            Some(raw) => queue.max_duration_s = raw,
            None => errors.push(format!(
                "invalid mods_queue.max_duration_s={value} (expected integer >= 0)"
            )),
        }
    }
    if let Some(value) = map.get("order") {
        match value.as_str() {
            Some("fifo") => queue.order = "fifo".into(),
            Some("lifo") => queue.order = "lifo".into(),
            _ => errors.push(format!(
                "invalid mods_queue.order={value} (expected fifo|lifo)"
            )),
        }
    }
    if let Some(value) = map.get("validate_on_update") {
        match value.as_bool() {
            Some(raw) => queue.validate_on_update = raw,
            None => errors.push(format!(
                "invalid mods_queue.validate_on_update={value} (expected bool)"
            )),
        }
    }
    if let Some(value) = map.get("persist") {
        match value.as_bool() {
            Some(raw) => queue.persist = raw,
            None => errors.push(format!(
                "invalid mods_queue.persist={value} (expected bool)"
            )),
        }
    }
    if let Some(value) = map.get("keep_failed_staging") {
        match value.as_bool() {
            Some(raw) => queue.keep_failed_staging = raw,
            None => errors.push(format!(
                "invalid mods_queue.keep_failed_staging={value} (expected bool)"
            )),
        }
    }
}

fn resolve(config: &mut Config) {
    config.sentinel_dir = absolutize(config.sentinel_dir.clone());
    if let Some(signatures) = config.signatures.take() {
        config.signatures = Some(absolutize(signatures));
    }
}

fn absolutize(path: PathBuf) -> PathBuf {
    let joined = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    joined.components().collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UiKind {
    Bool,
    Str,
    Int,
    Enum,
    Map,
}

impl UiKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Str => "string",
            Self::Int => "int",
            Self::Enum => "enum",
            Self::Map => "map",
        }
    }
}

pub struct UiField {
    pub key: &'static str,
    pub kind: UiKind,
    pub default: &'static str,
    pub options: &'static [&'static str],
    pub label: &'static str,
    pub help: &'static str,
    pub path: bool,
}

/// dstjit.json 的唯一键/默认值清单（CLI/Web 共用）。
pub const UI_FIELDS: &[UiField] = &[
    UiField {
        key: "steamcmd",
        kind: UiKind::Str,
        default: "",
        options: &[],
        label: "steamcmd 路径",
        help: "steamcmd 可执行文件",
        path: true,
    },
    UiField {
        key: "server_dir",
        kind: UiKind::Str,
        default: "",
        options: &[],
        label: "服务器目录",
        help: "DST 专服安装根目录",
        path: true,
    },
    UiField {
        key: "saves_root",
        kind: UiKind::Str,
        default: "",
        options: &[],
        label: "存档根目录",
        help: "包含 Cluster_* 的目录",
        path: true,
    },
    UiField {
        key: "lua_vm_type",
        kind: UiKind::Enum,
        default: "jit",
        options: &["jit", "puc"],
        label: "Lua VM",
        help: "jit（LuaJIT）或 puc（游戏自带 Lua 5.1）",
        path: false,
    },
    UiField {
        key: "disable_jit_when_server",
        kind: UiKind::Bool,
        default: "false",
        options: &[],
        label: "专服禁用 JIT",
        help: "专服模式下不使用 JIT",
        path: false,
    },
    UiField {
        key: "disable_game_scripts_zip",
        kind: UiKind::Bool,
        default: "false",
        options: &[],
        label: "禁用游戏 scripts.zip",
        help: "不使用游戏自带的 scripts.zip，改用独立脚本包",
        path: false,
    },
    UiField {
        key: "tick_probe",
        kind: UiKind::Bool,
        default: "true",
        options: &[],
        label: "Tick 耗时探针",
        help: "每 600 tick 记录一次调度耗时，并在控制台查看 p50/p95/p99",
        path: false,
    },
    UiField {
        key: "fail_safe",
        kind: UiKind::Enum,
        default: "run_game_and_log_error",
        options: &["run_game_and_log_error"],
        label: "失败策略",
        help: "启动检查失败时记录错误，并继续使用游戏自带 Lua 运行",
        path: false,
    },
    UiField {
        key: "log_level",
        kind: UiKind::Enum,
        default: "info",
        options: &["error", "warn", "info", "debug", "trace"],
        label: "日志级别",
        help: "日志详细程度（error/warn/info/debug/trace）",
        path: false,
    },
    UiField {
        key: "signatures",
        kind: UiKind::Str,
        default: "",
        options: &[],
        label: "启动校验数据",
        help: "启动校验数据文件路径（signatures_server.json）",
        path: true,
    },
    UiField {
        key: "sentinel_dir",
        kind: UiKind::Str,
        default: "",
        options: &[],
        label: "运行状态目录",
        help: "运行状态与崩溃标记文件所在目录",
        path: true,
    },
    UiField {
        key: "relocations",
        kind: UiKind::Map,
        default: "{}",
        options: &[],
        label: "Lua 文件映射",
        help: "文件名 → 文件名 的 Lua 文件替换表",
        path: false,
    },
    UiField {
        key: "mods_queue.max_parallel",
        kind: UiKind::Int,
        default: "1",
        options: &[],
        label: "模组并发数",
        help: "同时进行的模组下载/更新任务数（1–4）",
        path: false,
    },
    UiField {
        key: "mods_queue.retry",
        kind: UiKind::Int,
        default: "1",
        options: &[],
        label: "模组重试次数",
        help: "失败或超时后的额外重试次数（0–3，默认 1 即最多跑两遍）",
        path: false,
    },
    UiField {
        key: "mods_queue.idle_timeout_s",
        kind: UiKind::Int,
        default: "300",
        options: &[],
        label: "模组静默超时",
        help: "两次进度事件之间允许的最长静默秒数，超时算一次失败",
        path: false,
    },
    UiField {
        key: "mods_queue.max_duration_s",
        kind: UiKind::Int,
        default: "3600",
        options: &[],
        label: "模组总时长上限",
        help: "单任务总时长兜底上限（秒，0 = 不限）",
        path: false,
    },
    UiField {
        key: "mods_queue.order",
        kind: UiKind::Enum,
        default: "fifo",
        options: &["fifo", "lifo"],
        label: "模组队列顺序",
        help: "fifo（先入先出）或 lifo（后入先出）",
        path: false,
    },
    UiField {
        key: "mods_queue.validate_on_update",
        kind: UiKind::Bool,
        default: "true",
        options: &[],
        label: "更新时校验文件",
        help: "模组更新调用 `dstjit mod update`（steamcmd 加 validate）",
        path: false,
    },
    UiField {
        key: "mods_queue.persist",
        kind: UiKind::Bool,
        default: "true",
        options: &[],
        label: "持久化模组队列",
        help: "待办队列写入 modqueue.json，serve 重启后保留",
        path: false,
    },
    UiField {
        key: "mods_queue.keep_failed_staging",
        kind: UiKind::Bool,
        default: "true",
        options: &[],
        label: "保留失败现场",
        help: "失败后保留 staging 目录，便于排查",
        path: false,
    },
];

pub fn ui_default(field: &UiField, server_dir: &Path, saves_root: &Path, lib_dir: &Path) -> Value {
    match field.key {
        "server_dir" => json!(server_dir.to_string_lossy()),
        "saves_root" => json!(saves_root.to_string_lossy()),
        "signatures" => json!(lib_dir.join("signatures_server.json").to_string_lossy()),
        "sentinel_dir" => json!(lib_dir.to_string_lossy()),
        _ => match field.kind {
            UiKind::Bool => json!(field.default.eq_ignore_ascii_case("true")),
            UiKind::Int => json!(field.default.parse::<i64>().unwrap_or(0)),
            UiKind::Map => json!({}),
            _ => json!(field.default),
        },
    }
}

/// 整数型 UI 字段的取值范围（schema / 后端校验共用）。
pub fn ui_int_range(key: &str) -> Option<(i64, i64)> {
    match key {
        "mods_queue.max_parallel" => Some((1, 4)),
        "mods_queue.retry" => Some((0, 3)),
        "mods_queue.idle_timeout_s" => Some((1, 86_400)),
        "mods_queue.max_duration_s" => Some((0, 604_800)),
        _ => None,
    }
}

pub fn ui_enum_canonical(field: &UiField, text: &str) -> Option<&'static str> {
    field
        .options
        .iter()
        .find(|option| option.eq_ignore_ascii_case(text))
        .copied()
        .or_else(|| {
            (field.key == "lua_vm_type" && text.eq_ignore_ascii_case("game")).then_some("game")
        })
}

pub fn ui_schema_options(field: &UiField) -> Vec<&'static str> {
    let mut options = field.options.to_vec();
    if field.key == "lua_vm_type" {
        options.push("game");
    }
    options
}

pub fn resolve_ui_path(text: &str) -> PathBuf {
    absolutize(PathBuf::from(text))
}

fn fail_safe_str(policy: FailSafePolicy) -> &'static str {
    match policy {
        FailSafePolicy::RunGameAndLogError => "run_game_and_log_error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"{
        "lua_vm_type": "game",
        "disable_jit_when_server": false,
        "disable_game_scripts_zip": true,
        "tick_probe": false,
        "relocations": { "a.lua": "b.lua" },
        "fail_safe": "run_game_and_log_error",
        "log_level": "debug",
        "signatures": "sig.json",
        "sentinel_dir": "/tmp/dstjit-test-sentinel"
    }"#;

    #[test]
    fn parses_all_fields() {
        let loaded = parse_text(FULL, Path::new("test.json"));
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        assert_eq!(loaded.config.lua_vm_type, GameLuaType::Game);
        assert!(!loaded.config.disable_jit_when_server);
        assert!(loaded.config.disable_game_scripts_zip);
        // 默认 true；下面显式写 false 的用例验证可关闭。
        assert!(!loaded.config.tick_probe);
        assert_eq!(
            loaded.config.relocations.get("a.lua").map(String::as_str),
            Some("b.lua")
        );
        assert_eq!(loaded.config.fail_safe, FailSafePolicy::RunGameAndLogError);
        assert_eq!(loaded.config.log_level, "debug");
        assert_eq!(
            loaded
                .config
                .signatures
                .as_deref()
                .and_then(|p| p.file_name()),
            Some(std::ffi::OsStr::new("sig.json"))
        );
        assert_eq!(
            loaded.config.sentinel_dir,
            PathBuf::from("/tmp/dstjit-test-sentinel")
        );
    }

    #[test]
    fn bad_json_falls_back_with_reason() {
        let loaded = parse_text("{ not json", Path::new("bad.json"));
        assert!(!loaded.errors.is_empty());
        assert_eq!(loaded.config, resolved_default());
    }

    #[test]
    fn missing_and_invalid_fields_fall_back_with_reason() {
        let loaded = parse_text(
            r#"{"lua_vm_type":"bogus","disable_jit_when_server":"no"}"#,
            Path::new("partial.json"),
        );
        let reasons = loaded.errors.join("; ");
        assert!(reasons.contains("invalid lua_vm_type"));
        assert!(reasons.contains("invalid disable_jit_when_server"));
        assert!(reasons.contains("missing fail_safe"));
        assert!(reasons.contains("missing log_level"));
        assert!(reasons.contains("missing signatures"));
        assert!(reasons.contains("missing sentinel_dir"));
        assert_eq!(loaded.config, resolved_default());
    }

    #[test]
    fn disable_jit_false_is_echoed() {
        let loaded = parse_text(FULL, Path::new("test.json"));
        let line = loaded.config.effective_line();
        assert!(line.starts_with("config: lua_vm_type=game"));
        assert!(line.contains("disable_jit_when_server=false"));
        assert!(line.contains("tick_probe=false"));
        assert!(line.contains("fail_safe=run_game_and_log_error"));
        assert!(line.contains("sentinel_dir=/tmp/dstjit-test-sentinel"));
    }

    #[test]
    fn relative_sentinel_dir_is_absolutized() {
        let loaded = parse_text(
            r#"{"sentinel_dir":"./unsafedata","lua_vm_type":"jit","disable_jit_when_server":true,"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json"}"#,
            Path::new("test.json"),
        );
        assert!(loaded.config.sentinel_dir.is_absolute());
        assert!(loaded.config.sentinel_dir.ends_with("unsafedata"));
    }

    #[test]
    fn vm_env_overrides_file_value() {
        let mut loaded = parse_text(FULL, Path::new("test.json"));
        assert_eq!(loaded.config.lua_vm_type, GameLuaType::Game);
        apply_vm_override(&mut loaded.config, "jit").unwrap();
        assert_eq!(loaded.config.lua_vm_type, GameLuaType::Jit);
        assert!(
            loaded
                .config
                .effective_line()
                .starts_with("config: lua_vm_type=jit")
        );
    }

    #[test]
    fn vm_env_accepts_puc_alias() {
        let mut loaded = parse_text(FULL, Path::new("test.json"));
        apply_vm_override(&mut loaded.config, "puc").unwrap();
        assert_eq!(loaded.config.lua_vm_type, GameLuaType::Game);
    }

    #[test]
    fn invalid_vm_env_keeps_file_value_and_reports() {
        let mut loaded = parse_text(FULL, Path::new("test.json"));
        let err = apply_vm_override(&mut loaded.config, "bogus").unwrap_err();
        assert!(err.contains("DSTJIT_LUA_VM"));
        assert_eq!(loaded.config.lua_vm_type, GameLuaType::Game);
    }

    #[test]
    fn tick_probe_optional_bool() {
        let loaded = parse_text(
            r#"{"tick_probe":true,"lua_vm_type":"jit","disable_jit_when_server":false,"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json","sentinel_dir":"/tmp/x"}"#,
            Path::new("test.json"),
        );
        assert!(loaded.config.tick_probe);
        let loaded = parse_text(
            r#"{"tick_probe":"yes","lua_vm_type":"jit","disable_jit_when_server":false,"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json","sentinel_dir":"/tmp/x"}"#,
            Path::new("test.json"),
        );
        // 非法值回退到默认值 true。
        assert!(loaded.config.tick_probe);
        assert!(
            loaded
                .errors
                .iter()
                .any(|error| error.contains("invalid tick_probe"))
        );
    }

    #[test]
    fn tick_probe_defaults_to_true_when_missing() {
        let loaded = parse_text(
            r#"{"lua_vm_type":"jit","disable_jit_when_server":false,"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json","sentinel_dir":"/tmp/x"}"#,
            Path::new("test.json"),
        );
        assert!(loaded.config.tick_probe);
    }

    #[test]
    fn mods_queue_defaults_and_overrides() {
        let loaded = parse_text(
            r#"{"lua_vm_type":"jit","disable_jit_when_server":false,"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json","sentinel_dir":"/tmp/x"}"#,
            Path::new("test.json"),
        );
        assert_eq!(loaded.config.mods_queue, ModsQueueConfig::default());

        let loaded = parse_text(
            r#"{
                "lua_vm_type": "jit",
                "disable_jit_when_server": false,
                "fail_safe": "run_game_and_log_error",
                "log_level": "info",
                "signatures": "sig.json",
                "sentinel_dir": "/tmp/x",
                "mods_queue": {
                    "max_parallel": 2,
                    "retry": 0,
                    "idle_timeout_s": 1,
                    "max_duration_s": 5,
                    "order": "lifo",
                    "validate_on_update": false,
                    "persist": false,
                    "keep_failed_staging": false
                }
            }"#,
            Path::new("test.json"),
        );
        assert_eq!(
            loaded.config.mods_queue,
            ModsQueueConfig {
                max_parallel: 2,
                retry: 0,
                idle_timeout_s: 1,
                max_duration_s: 5,
                order: "lifo".into(),
                validate_on_update: false,
                persist: false,
                keep_failed_staging: false,
            }
        );
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
    }

    #[test]
    fn mods_queue_invalid_values_fall_back() {
        let loaded = parse_text(
            r#"{
                "lua_vm_type": "jit",
                "disable_jit_when_server": false,
                "fail_safe": "run_game_and_log_error",
                "log_level": "info",
                "signatures": "sig.json",
                "sentinel_dir": "/tmp/x",
                "mods_queue": { "max_parallel": 9, "retry": 4, "order": "random" }
            }"#,
            Path::new("test.json"),
        );
        assert_eq!(loaded.config.mods_queue, ModsQueueConfig::default());
        let reasons = loaded.errors.join("; ");
        assert!(
            reasons.contains("invalid mods_queue.max_parallel"),
            "{reasons}"
        );
        assert!(reasons.contains("invalid mods_queue.retry"), "{reasons}");
        assert!(reasons.contains("invalid mods_queue.order"), "{reasons}");
    }

    #[test]
    fn queue_ui_fields_have_defaults_and_ranges() {
        let keys = [
            "mods_queue.max_parallel",
            "mods_queue.retry",
            "mods_queue.idle_timeout_s",
            "mods_queue.max_duration_s",
            "mods_queue.order",
            "mods_queue.validate_on_update",
            "mods_queue.persist",
            "mods_queue.keep_failed_staging",
        ];
        for key in keys {
            let field = UI_FIELDS
                .iter()
                .find(|field| field.key == key)
                .unwrap_or_else(|| panic!("missing {key}"));
            let value = ui_default(
                field,
                Path::new("/srv"),
                Path::new("/saves"),
                Path::new("/lib"),
            );
            assert!(!value.is_null(), "{key}");
        }
        assert_eq!(ui_int_range("mods_queue.max_parallel"), Some((1, 4)));
        assert_eq!(ui_int_range("mods_queue.retry"), Some((0, 3)));
        let idle = UI_FIELDS
            .iter()
            .find(|field| field.key == "mods_queue.idle_timeout_s")
            .unwrap();
        assert_eq!(idle.default, "300");
        let max = UI_FIELDS
            .iter()
            .find(|field| field.key == "mods_queue.max_duration_s")
            .unwrap();
        assert_eq!(max.default, "3600");
    }

    #[test]
    fn load_path_reads_tick_probe_without_env_override() {
        let path = std::env::temp_dir().join(format!(
            "dstjit-tick-probe-config-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, r#"{"tick_probe":true}"#).unwrap();
        let loaded = load_path(&path);
        let _ = std::fs::remove_file(&path);
        assert!(loaded.config.tick_probe);
    }

    fn resolved_default() -> Config {
        let mut config = Config::default();
        resolve(&mut config);
        config
    }
}
