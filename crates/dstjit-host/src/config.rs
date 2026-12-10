//! 配置：先只支持环境变量 + 一个 JSON（后续再补 modinfo / 存档级联）。
//!
//! 与上游键名兼容：`LuaVmType` / `DisableJITWhenServer` / `EnabledGenGC`。

use dstjit_common::{GameLuaType, keys};

#[derive(Debug, Clone)]
pub struct Config {
    pub lua_vm_type: GameLuaType,
    /// 专服上强制回退 PUC（等价上游 DisableJITWhenServer 的反向开关）
    pub disable_vm: bool,
    pub log_level: String,
    /// 签名库路径；空 = 在 mod 目录旁找 `signatures_server.json`
    pub signature_db: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lua_vm_type: GameLuaType::Jit,
            disable_vm: false,
            log_level: "info".into(),
            signature_db: None,
        }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let mut c = Self::default();
        if let Ok(v) = std::env::var(keys::LUA_VM_TYPE) {
            if let Some(t) = GameLuaType::parse(&v) {
                c.lua_vm_type = t;
            } else {
                log::warn!("{}=`{v}` 非法，按 jit 处理", keys::LUA_VM_TYPE);
            }
        }
        if std::env::var("DSTJIT_DISABLE_VM").is_ok_and(|v| v == "1") {
            c.disable_vm = true;
        }
        if let Ok(v) = std::env::var(keys::LOG_LEVEL) {
            c.log_level = v;
        }
        if let Ok(v) = std::env::var("DSTJIT_SIGNATURE_DB") {
            c.signature_db = Some(v);
        }
        c
    }
}
