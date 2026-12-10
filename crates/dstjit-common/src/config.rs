//! 配置键名与取值。键名与上游 modinfo/JSON 兼容（`docs/04-rust-port.md` 分层映射表）。

use serde::{Deserialize, Serialize};

/// 上游 `GameLuaType` 的裁剪版：只保留我们要实现的两套（`docs/04-rust-port.md` 决策记录）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GameLuaType {
    /// LuaJIT（默认）
    #[default]
    Jit,
    /// 游戏自带的 PUC Lua 5.1（启动时二选一，不热切换）
    Game,
}

impl GameLuaType {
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

pub mod keys {
    pub const LUA_VM_TYPE: &str = "LuaVmType";
    pub const DISABLE_JIT_WHEN_SERVER: &str = "DisableJITWhenServer";
    pub const ENABLED_GEN_GC: &str = "EnabledGenGC";
    pub const LOG_LEVEL: &str = "log_level";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_vm_type_aliases() {
        assert_eq!(GameLuaType::parse("LuaJIT"), Some(GameLuaType::Jit));
        assert_eq!(GameLuaType::parse("game"), Some(GameLuaType::Game));
        assert_eq!(GameLuaType::parse("puc"), Some(GameLuaType::Game));
        assert_eq!(GameLuaType::parse("nope"), None);
    }

    #[test]
    fn default_is_jit() {
        assert_eq!(GameLuaType::default(), GameLuaType::Jit);
    }
}
