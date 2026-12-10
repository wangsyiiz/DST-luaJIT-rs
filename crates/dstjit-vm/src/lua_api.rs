//! 接管面：上游只接管 `lua_` / `luaL_` / `luaopen_` 三类导出
//! （`DontStarveSignature.cpp:40-42` 的 `is_lua_signature_export`）。

pub fn is_lua_api_name(name: &str) -> bool {
    name.starts_with("lua_") || name.starts_with("luaL_") || name.starts_with("luaopen_")
}

/// 必须单独对待的那个：它不是普通 API，而是 state 创建的入口（VM anchor）。
pub const VM_ANCHOR: &str = "lua_newstate";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_lua_exports() {
        assert!(is_lua_api_name("lua_pcall"));
        assert!(is_lua_api_name("luaL_newstate"));
        assert!(is_lua_api_name("luaopen_base"));
        assert!(!is_lua_api_name("SDL_Init"));
        assert_eq!(VM_ANCHOR, "lua_newstate");
    }
}
