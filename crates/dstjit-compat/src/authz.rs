//! mod 能力授权：引擎 `GLOBAL.jit/ffi/bit` 默认不可见。
//!
//! 上游：每个声明 `modinfo.luajit_compatible` 的 mod 拿到自己的 `jit/bit/ffi/debug` 副本；
//! 其余 mod 只见 scrub 过的 stock 库（`require("ffi")` 报 stock 错误）。

/// mod 声明的能力级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModCapability {
    /// 未声明：只能看到被 scrub 的 stock Lua 5.1 库
    Stock,
    /// 声明 luajit_compatible：拿到 jit/bit/ffi 私有副本
    LuaJit,
}

pub fn capability_from_modinfo(luajit_compatible: Option<&str>) -> ModCapability {
    match luajit_compatible {
        Some(v) if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("table") => {
            ModCapability::LuaJit
        }
        _ => ModCapability::Stock,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declares_jit_only_when_true() {
        assert_eq!(capability_from_modinfo(Some("true")), ModCapability::LuaJit);
        assert_eq!(capability_from_modinfo(Some("false")), ModCapability::Stock);
        assert_eq!(capability_from_modinfo(None), ModCapability::Stock);
    }
}
