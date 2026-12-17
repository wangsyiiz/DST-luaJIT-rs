//! 10c S3：`require` / `kleiloadlua` 的**文件名重定向**（v1：只做 relocation）。
//!
//! 钩的是 C 函数体入口，闭包的 impl 指针仍是同一地址，所以 `what="C"`、nups、
//! `tostring`、键全部天然不变。替换体只改第 1 个实参，然后经 trampoline 调原生。

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};

/// 不透明 `lua_State*`。
pub type LuaState = c_void;

/// `LUA_TFUNCTION`（Lua 5.1 / LuaJIT 一致）。
pub const LUA_TFUNCTION: c_int = 6;
/// `LUAJIT_MODE_OFF | LUAJIT_MODE_ALLFUNC`：对函数及其子原型关闭 JIT
///（对应 `jit.off(fn, true)`，PROTO_NOJIT）。
pub const LUAJIT_MODE_OFF_ALLFUNC: c_int = 0x0000 | 3;

/// 替换体需要的三个 Lua C API（运行期从签名库地址解析）。
#[derive(Clone, Copy)]
pub struct LuaRedirectApi {
    /// `const char *lua_tolstring(lua_State *L, int idx, size_t *len)`
    pub tolstring: unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char,
    /// `const char *lua_pushstring(lua_State *L, const char *s)`
    pub pushstring: unsafe extern "C" fn(*mut LuaState, *const c_char) -> *const c_char,
    /// `int lua_replace(lua_State *L, int idx)`
    pub replace: unsafe extern "C" fn(*mut LuaState, c_int) -> c_int,
}

/// 加密模组 `PROTO_NOJIT` 需要的额外 Lua/LuaJIT API。
#[derive(Clone, Copy)]
pub struct LuaModGuardApi {
    /// `int lua_type(lua_State *L, int idx)`
    pub lua_type: unsafe extern "C" fn(*mut LuaState, c_int) -> c_int,
    /// `int luaJIT_setmode(lua_State *L, int idx, int mode)`
    pub lua_jit_setmode: unsafe extern "C" fn(*mut LuaState, c_int, c_int) -> c_int,
}

/// `<原文件名> → <新文件名>`，**一层替换，不递归**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelocationTable {
    map: BTreeMap<String, String>,
}

impl RelocationTable {
    pub fn from_pairs<I>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (String, String)>,
    {
        Self {
            map: pairs.into_iter().collect(),
        }
    }

    pub fn insert(&mut self, from: impl Into<String>, to: impl Into<String>) {
        self.map.insert(from.into(), to.into());
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// 只查一层：`a→b` 命中就返回 `b`，不会再查 `b→c`。
    pub fn rewrite(&self, name: &str) -> Option<&str> {
        self.map.get(name).map(String::as_str)
    }
}

/// 读取第 1 个实参名（若命中重定向表则先就地改写并返回改写后的名字）。
///
/// 与 [`redirect_first_arg`] 使用同一套一层改写规则；区别是调用方还需要
/// 知道生效后的文件名（`kleiloadlua` 的加密模组判定）。表为空时只读不改。
///
/// # Safety
/// `l` 必须是当前有效的 `lua_State*`；`api` 的指针必须属于同一 Lua 实现。
pub unsafe fn effective_first_arg_name(
    l: *mut LuaState,
    api: &LuaRedirectApi,
    table: &RelocationTable,
) -> Option<String> {
    if l.is_null() {
        return None;
    }
    // SAFETY: 由调用方保证 l 有效。
    let name_ptr = unsafe { (api.tolstring)(l, 1, std::ptr::null_mut()) };
    if name_ptr.is_null() {
        return None;
    }
    // SAFETY: lua_tolstring 返回 NUL 结尾字符串，只要 l 有效。
    let original = unsafe { CStr::from_ptr(name_ptr) }
        .to_string_lossy()
        .into_owned();
    if !table.is_empty()
        && let Some(new_name) = table.rewrite(&original)
        && let Ok(new_c) = CString::new(new_name)
    {
        // SAFETY: pushstring 复制字符串；replace 用栈顶替换第 1 参并弹栈。
        unsafe {
            (api.pushstring)(l, new_c.as_ptr());
            (api.replace)(l, 1);
        }
        return Some(new_name.to_string());
    }
    Some(original)
}

/// 若第 1 参是字符串且命中重定向表，则 `lua_pushstring` + `lua_replace(L,1)`
/// 改写它（一层）；然后无条件经 `original`（trampoline）调原生并返回其返回值。
///
/// # Safety
/// `l` 必须是当前有效的 `lua_State*`；`original` 必须是该目标函数的 trampoline；
/// `api` 的三个指针必须属于同一个 Lua 实现（PUC 或 LuaJIT）。
pub unsafe fn redirect_first_arg(
    l: *mut LuaState,
    api: &LuaRedirectApi,
    table: &RelocationTable,
    original: usize,
) -> c_int {
    if !table.is_empty() && !l.is_null() {
        // SAFETY: 由调用方保证 l 有效。
        let name_ptr = unsafe { (api.tolstring)(l, 1, std::ptr::null_mut()) };
        if !name_ptr.is_null() {
            // SAFETY: lua_tolstring 返回 NUL 结尾字符串，只要 l 有效。
            let name = unsafe { CStr::from_ptr(name_ptr) };
            if let Ok(name) = name.to_str()
                && let Some(new_name) = table.rewrite(name)
                && let Ok(new_c) = CString::new(new_name)
            {
                // SAFETY: pushstring 复制字符串；replace 用栈顶替换第 1 参并弹栈。
                unsafe {
                    (api.pushstring)(l, new_c.as_ptr());
                    (api.replace)(l, 1);
                }
            }
        }
    }

    if original == 0 {
        return 0;
    }
    // SAFETY: 由调用方保证 original 是该 C 函数的合法入口（trampoline）。
    let f: unsafe extern "C" fn(*mut LuaState) -> c_int = unsafe { std::mem::transmute(original) };
    unsafe { f(l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocation_is_one_level() {
        let mut t = RelocationTable::default();
        t.insert("a", "b");
        t.insert("b", "c");
        assert_eq!(t.rewrite("a"), Some("b"));
        assert_eq!(t.rewrite("b"), Some("c"));
        assert_eq!(t.rewrite("missing"), None);
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn empty_table_rewrites_nothing() {
        let t = RelocationTable::default();
        assert!(t.is_empty());
        assert_eq!(t.rewrite("a"), None);
    }
}
