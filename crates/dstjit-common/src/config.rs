//! 配置键名、默认值与强类型取值。键名与上游 modinfo/JSON 兼容
//! （`docs/04-rust-port.md` 分层映射表）。
//!
//! 契约（见 `docs/08-seams.md` "配置→全体"）：
//! - JSON 反序列化时**缺键取默认**（`#[serde(default)]`）；
//! - 非法值（未知枚举项/错误类型）返回 [`Error::Config`]，不 panic；
//! - 所有"仅启动时读"的键在文档注释里写明**谁在读它**，禁止运行期热切换。

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// VM 选择。只在启动时读一次；运行期不做热切换。
///
/// 读者：`dstjit-host::inject`（决定本次是否走 VM 替换）、`dstjit-vm::state::VmKind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LuaVmType {
    /// LuaJIT（默认）。
    #[default]
    Jit,
    /// 游戏自带的 PUC Lua 5.1（启动时二选一，不热切换）。
    Game,
}

impl LuaVmType {
    /// 兼容旧键值的宽松解析（大小写不敏感，允许别名）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "jit" | "luajit" => Some(Self::Jit),
            "game" | "puc" | "lua51" | "5.1" => Some(Self::Game),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jit => "jit",
            Self::Game => "game",
        }
    }
}

impl FromStr for LuaVmType {
    type Err = Error;

    /// 非法值 → [`Error::Config`]，供不经过 serde 的调用方使用。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or_else(|| Error::Config(format!("非法 LuaVmType: `{s}`")))
    }
}

/// 旧名字，保留给已按 `GameLuaType` 写好的模块；语义与 [`LuaVmType`] 相同。
pub type GameLuaType = LuaVmType;

/// 签名/接管失败时的策略。
///
/// 读者：`dstjit-host` 的失败路径与日志/报告（老板口径：签名失效**直接报 Error**，
/// 但进程继续按 game 跑）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FailSafePolicy {
    /// 记录 Error 后按游戏自带 PUC 继续，不中断进程。
    #[default]
    #[serde(rename = "RunGameAndLogError")]
    RunGameAndLogError,
}

/// 日志级别。
///
/// 读者：`dstjit-host::logging`（初始化 logger）；CLI 的 `env_logger` 也接受同名值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

/// 目标 build 身份：用于拒绝"版本不对"的签名库。
///
/// 读者：`dstjit-sig` 装载签名库时做校验；`dstjit-host` 只透传，不自行解码。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BuildId {
    /// 目标二进制内容的前 16 位十六进制摘要（按 `dstjit-sig` 的定义）。
    /// 读者：`dstjit-sig`（拒绝版本不匹配的签名库）、`dstjit-host`（错误报告）。
    pub sha16: String,
    /// 布局指纹：导出表/段布局相关的摘要，用于判断偏移是否仍可信。
    /// 读者：`dstjit-sig`（schema v2 的 `build_id` 字段）。
    pub layout_digest: String,
}

/// 顶层配置。JSON 缺键取默认；非法值返回 [`Error::Config`]。
///
/// 所有键都在**启动时**解析一次；运行期只读，不热切换。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 读者：`dstjit-host::inject`（选 VM）、`dstjit-vm::state`（建 state 时分流）。
    #[serde(rename = "LuaVmType")]
    pub lua_vm_type: LuaVmType,
    /// 读者：`dstjit-host` 的启动编排。默认 `true` —— 专服默认不装 VM（照上游语义）。
    #[serde(rename = "DisableJITWhenServer")]
    pub disable_jit_when_server: bool,
    /// 读者：`dstjit-host` 失败路径。签名/接管失败只报 Error，不阻止进程按 game 跑。
    #[serde(rename = "FailSafePolicy")]
    pub fail_safe_policy: FailSafePolicy,
    /// 读者：`dstjit-host::logging`。
    #[serde(rename = "log_level", alias = "LogLevel")]
    pub log_level: LogLevel,
    /// 读者：`dstjit-sig`（比对签名库）、`dstjit-host`（错误报告）。
    #[serde(rename = "BuildId")]
    pub build_id: BuildId,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lua_vm_type: LuaVmType::Jit,
            disable_jit_when_server: true,
            fail_safe_policy: FailSafePolicy::RunGameAndLogError,
            log_level: LogLevel::Info,
            build_id: BuildId::default(),
        }
    }
}

impl Config {
    /// 从 JSON 文本解析。缺键走默认；非法值/类型错误 → [`Error::Config`]，绝不 panic。
    pub fn from_json_str(text: &str) -> Result<Self, Error> {
        serde_json::from_str(text).map_err(|e| Error::Config(format!("配置 JSON 非法: {e}")))
    }

    /// 从文件读取并解析（同 [`Config::from_json_str`]）。
    pub fn load(path: &std::path::Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json_str(&text)
    }
}

/// 上游 JSON/modinfo 的键名。
pub mod keys {
    pub const LUA_VM_TYPE: &str = "LuaVmType";
    pub const DISABLE_JIT_WHEN_SERVER: &str = "DisableJITWhenServer";
    pub const FAIL_SAFE_POLICY: &str = "FailSafePolicy";
    pub const ENABLED_GEN_GC: &str = "EnabledGenGC";
    pub const LOG_LEVEL: &str = "log_level";
    pub const BUILD_ID: &str = "BuildId";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_vm_type_aliases() {
        assert_eq!(LuaVmType::parse("LuaJIT"), Some(LuaVmType::Jit));
        assert_eq!(LuaVmType::parse("game"), Some(LuaVmType::Game));
        assert_eq!(LuaVmType::parse("puc"), Some(LuaVmType::Game));
        assert!(LuaVmType::parse("nope").is_none());
    }

    #[test]
    fn defaults_match_upstream() {
        let c = Config::default();
        assert_eq!(c.lua_vm_type, LuaVmType::Jit);
        assert!(c.disable_jit_when_server, "专服默认不装 VM");
        assert_eq!(c.fail_safe_policy, FailSafePolicy::RunGameAndLogError);
        assert_eq!(c.log_level, LogLevel::Info);
        assert_eq!(c.build_id, BuildId::default());
    }

    #[test]
    fn missing_keys_use_defaults() {
        let c = Config::from_json_str("{}").expect("empty config is valid");
        assert_eq!(c, Config::default());
        let partial =
            Config::from_json_str(r#"{"LuaVmType":"game"}"#).expect("partial config is valid");
        assert_eq!(partial.lua_vm_type, LuaVmType::Game);
        assert!(partial.disable_jit_when_server);
        let alias =
            Config::from_json_str(r#"{"LogLevel":"debug"}"#).expect("LogLevel alias is accepted");
        assert_eq!(alias.log_level, LogLevel::Debug);
    }

    #[test]
    fn serde_roundtrip() {
        let c = Config {
            lua_vm_type: LuaVmType::Game,
            disable_jit_when_server: false,
            fail_safe_policy: FailSafePolicy::RunGameAndLogError,
            log_level: LogLevel::Debug,
            build_id: BuildId {
                sha16: "0123456789abcdef".into(),
                layout_digest: "deadbeef".into(),
            },
        };
        let json = serde_json::to_string(&c).expect("serialize config");
        let back = Config::from_json_str(&json).expect("deserialize config");
        assert_eq!(back, c);
    }

    #[test]
    fn invalid_values_are_errors_not_panics() {
        let bad_vm = r#"{"LuaVmType":"jit_gen"}"#;
        assert!(matches!(
            Config::from_json_str(bad_vm),
            Err(Error::Config(_))
        ));

        let bad_policy = r#"{"FailSafePolicy":"Crash"}"#;
        assert!(matches!(
            Config::from_json_str(bad_policy),
            Err(Error::Config(_))
        ));

        let bad_bool = r#"{"DisableJITWhenServer":"yes"}"#;
        assert!(matches!(
            Config::from_json_str(bad_bool),
            Err(Error::Config(_))
        ));

        assert!(matches!(
            "bogus".parse::<LuaVmType>(),
            Err(Error::Config(_))
        ));
    }
}
