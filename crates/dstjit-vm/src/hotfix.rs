//! 引擎侧 hotfix 的安装与替代实现。
//!
//! 第一处：`engine.register_debug_getsize`。原函数在 PUC 5.1 上读
//! `L->base`（`[L+0x18]`）构造 upvalue；在 LuaJIT 上 `+0x18` 是
//! `gclist`，解引用即崩。我们的替代体只用公开 Lua C API：
//!
//! ```text
//! lua_getfield(L, LUA_GLOBALSINDEX, "debug")
//! if (table) {
//!     lua_pushcclosure(L, ds_debug_getsize, 0)
//!     lua_setfield(L, -2, "getsize")
//! }
//! lua_settop(L, -1)   // 复现原函数的栈深；见下面 body 内注释
//! ```
//!
//! `ds_debug_getsize` 同样不读任何 `lua_State`/`global_State` 字段：
//! table 用 `lua_next` 遍历计数，其它类型用 `lua_objlen`，失败返回 0。

use std::ffi::{c_char, c_int};
use std::sync::atomic::{AtomicUsize, Ordering};

use dstjit_common::Error;
use dstjit_sig::LocatedHotfix;

use crate::seams::{HookHandle, HookInstaller};
use crate::state_create::LuaState;

/// `LUA_GLOBALSINDEX`（Lua 5.1 伪索引）。
pub const LUA_GLOBALSINDEX: c_int = -10002;
/// `LUA_TTABLE`.
const LUA_TTABLE: c_int = 5;
/// 表遍历上限：`debug.getsize` 只是估算，不能让超大表把服务端卡住。
const MAX_TABLE_COUNT: usize = 100_000;

type LuaGetField = unsafe extern "C" fn(LuaState, c_int, *const c_char);
type LuaSetField = unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int;
type LuaSetTop = unsafe extern "C" fn(LuaState, c_int);
type LuaPushCClosure =
    unsafe extern "C" fn(LuaState, Option<unsafe extern "C" fn(LuaState) -> c_int>, c_int);
type LuaType = unsafe extern "C" fn(LuaState, c_int) -> c_int;
type LuaObjLen = unsafe extern "C" fn(LuaState, c_int) -> usize;
type LuaPushNil = unsafe extern "C" fn(LuaState);
type LuaNext = unsafe extern "C" fn(LuaState, c_int) -> c_int;
type LuaPushInteger = unsafe extern "C" fn(LuaState, isize);
type LuaGetTop = unsafe extern "C" fn(LuaState) -> c_int;

static GETFIELD: AtomicUsize = AtomicUsize::new(0);
static SETFIELD: AtomicUsize = AtomicUsize::new(0);
static SETTOP: AtomicUsize = AtomicUsize::new(0);
static PUSHCCLOSURE: AtomicUsize = AtomicUsize::new(0);
static TYPE: AtomicUsize = AtomicUsize::new(0);
static OBJLEN: AtomicUsize = AtomicUsize::new(0);
static PUSHNIL: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(0);
static PUSHINTEGER: AtomicUsize = AtomicUsize::new(0);
static GETTOP: AtomicUsize = AtomicUsize::new(0);
static DEBUG_CALLS: AtomicUsize = AtomicUsize::new(0);

fn store(slot: &AtomicUsize, value: usize) {
    slot.store(value, Ordering::Release);
}

fn load(slot: &AtomicUsize) -> Option<usize> {
    let value = slot.load(Ordering::Acquire);
    (value != 0).then_some(value)
}

/// 用当前 JIT API 表预热 hotfix 需要的全部函数指针。
pub fn prime_api() -> Result<(), String> {
    prime_api_with(crate::resolve_api)
}

/// 测试/宿主可注入解析器；任何一个缺失都返回 Err（调用方回退 game）。
pub fn prime_api_with(resolve: impl Fn(&str) -> Option<usize>) -> Result<(), String> {
    let need = |name: &str| {
        resolve(name)
            .filter(|&addr| addr != 0)
            .ok_or_else(|| format!("hotfix API 缺少 {name}"))
    };
    store(&GETFIELD, need("lua_getfield")?);
    store(&SETFIELD, need("lua_setfield")?);
    store(&SETTOP, need("lua_settop")?);
    store(&PUSHCCLOSURE, need("lua_pushcclosure")?);
    store(&TYPE, need("lua_type")?);
    store(&OBJLEN, need("lua_objlen")?);
    store(&PUSHNIL, need("lua_pushnil")?);
    store(&NEXT, need("lua_next")?);
    store(&PUSHINTEGER, need("lua_pushinteger")?);
    store(&GETTOP, need("lua_gettop")?);
    Ok(())
}

/// 安装结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotfixOutcome {
    pub installed: Vec<(String, usize)>,
}

/// 按 `locate_hotfixes` 的结果逐条装钩。失败时撤销本轮已装的 hotfix
/// 并返回 Err；调用方负责把 VM 降级回 game。
pub fn install_hotfixes(
    located: &[LocatedHotfix],
    installer: &dyn HookInstaller,
) -> Result<HotfixOutcome, Error> {
    let mut installed: Vec<(String, usize, HookHandle)> = Vec::new();
    for hotfix in located {
        let site = match usize::try_from(hotfix.site) {
            Ok(site) => site,
            Err(_) => {
                rollback(installer, &installed);
                return Err(Error::Hook(dstjit_common::HookError::Patch(format!(
                    "hotfix {} 地址 0x{:x} 超出 usize",
                    hotfix.name, hotfix.site
                ))));
            }
        };
        let replacement = match replacement_for(&hotfix.name) {
            Some(addr) => addr,
            None => {
                rollback(installer, &installed);
                return Err(Error::Unsupported(format!(
                    "hotfix 未实现替代体: {}",
                    hotfix.name
                )));
            }
        };
        if installer.installed_trampoline(site).is_some()
            && let Err(e) = installer.revert_target(site)
        {
            rollback(installer, &installed);
            return Err(Error::Hook(dstjit_common::HookError::Patch(format!(
                "hotfix 先撤销 {} at 0x{:x}: {e}",
                hotfix.name, hotfix.site
            ))));
        }
        match installer.install(site, replacement) {
            Ok(hook) => {
                log::info!(
                    "hotfix: installed {} at 0x{:x} (rva=0x{:x}, stored_rva=0x{:x})",
                    hotfix.name,
                    hotfix.site,
                    hotfix.rva,
                    hotfix.stored_rva
                );
                installed.push((hotfix.name.clone(), site, hook.handle));
            }
            Err(e) => {
                rollback(installer, &installed);
                return Err(Error::Hook(dstjit_common::HookError::Patch(format!(
                    "hotfix 安装 {} at 0x{:x}: {e}",
                    hotfix.name, hotfix.site
                ))));
            }
        }
    }
    Ok(HotfixOutcome {
        installed: installed
            .into_iter()
            .map(|(name, site, _)| (name, site))
            .collect(),
    })
}

fn rollback(installer: &dyn HookInstaller, installed: &[(String, usize, HookHandle)]) {
    for (_, _, handle) in installed.iter().rev() {
        let _ = installer.revert(*handle);
    }
}

fn replacement_for(name: &str) -> Option<usize> {
    match name {
        dstjit_sig::hotfix::REGISTER_DEBUG_GETSIZE => {
            Some(replacement_register_debug_getsize as *const () as usize)
        }
        _ => None,
    }
}

/// 引擎调用的替代体入口。
unsafe extern "C" fn replacement_register_debug_getsize(l: LuaState) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        register_debug_getsize_body(l);
    }));
}

unsafe fn register_debug_getsize_body(l: LuaState) {
    let Some(getfield) =
        load(&GETFIELD).map(|p| unsafe { std::mem::transmute::<usize, LuaGetField>(p) })
    else {
        return;
    };
    let Some(pushcclosure) =
        load(&PUSHCCLOSURE).map(|p| unsafe { std::mem::transmute::<usize, LuaPushCClosure>(p) })
    else {
        return;
    };
    let Some(setfield) =
        load(&SETFIELD).map(|p| unsafe { std::mem::transmute::<usize, LuaSetField>(p) })
    else {
        return;
    };
    let Some(settop) = load(&SETTOP).map(|p| unsafe { std::mem::transmute::<usize, LuaSetTop>(p) })
    else {
        return;
    };
    let Some(lua_type) = load(&TYPE).map(|p| unsafe { std::mem::transmute::<usize, LuaType>(p) })
    else {
        return;
    };
    let gettop = load(&GETTOP).map(|p| unsafe { std::mem::transmute::<usize, LuaGetTop>(p) });
    let debug = hotfix_debug() && DEBUG_CALLS.fetch_add(1, Ordering::Relaxed) < 16;
    if let Some(gettop) = gettop
        && debug
    {
        eprintln!(
            "[dstjit] hotfix enter L=0x{:x} top={}",
            l as usize,
            unsafe { gettop(l) }
        );
    }
    const DEBUG: &[u8] = b"debug\0";
    const GETSIZE: &[u8] = b"getsize\0";
    unsafe { getfield(l, LUA_GLOBALSINDEX, DEBUG.as_ptr().cast()) };
    let ty = unsafe { lua_type(l, -1) };
    if debug {
        let top_now = gettop.map(|f| unsafe { f(l) }).unwrap_or(-1);
        eprintln!("[dstjit] hotfix debug type={ty} top_after_getfield={top_now}");
    }
    if ty == LUA_TTABLE {
        unsafe {
            pushcclosure(
                l,
                Some(ds_debug_getsize as unsafe extern "C" fn(LuaState) -> c_int),
                0,
            );
            setfield(l, -2, GETSIZE.as_ptr().cast());
        }
    }
    // 原函数在栈上留下 `lua_getfield` 推入的 "debug" 值：它先
    // `lua_createtable` 多推一个表，最后 `lua_settop(L, -2)` 只弹掉
    // 那个表。这里没有多推表，所以 `settop(L, -1)`（保持当前 top）
    // 才能复现同一栈深；若按字面 `settop(L, -2)` 会把 "debug" 也弹掉，
    // 引擎后续的 luaL_loadstring/pcall 会看到少一格栈，实际会报
    // "attempt to index a string value"。
    unsafe { settop(l, -1) };
    if debug && let Some(gettop) = gettop {
        eprintln!("[dstjit] hotfix exit top={}", unsafe { gettop(l) });
    }
}

fn hotfix_debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DSTJIT_HOTFIX_DEBUG").is_some())
}

/// `debug.getsize` 的替代实现：只用公开 API，绝不读 `lua_State` 内部。
unsafe extern "C" fn ds_debug_getsize(l: LuaState) -> c_int {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        ds_debug_getsize_body(l)
    }))
    .unwrap_or(0)
}

unsafe fn ds_debug_getsize_body(l: LuaState) -> c_int {
    let Some(gettop) = load(&GETTOP).map(|p| unsafe { std::mem::transmute::<usize, LuaGetTop>(p) })
    else {
        return 0;
    };
    if unsafe { gettop(l) } < 1 {
        return 0;
    }
    let Some(lua_type) = load(&TYPE).map(|p| unsafe { std::mem::transmute::<usize, LuaType>(p) })
    else {
        return 0;
    };
    let ty = unsafe { lua_type(l, 1) };
    let estimate = if ty == LUA_TTABLE {
        unsafe { count_table_entries(l) }
    } else {
        let Some(objlen) =
            load(&OBJLEN).map(|p| unsafe { std::mem::transmute::<usize, LuaObjLen>(p) })
        else {
            return 0;
        };
        unsafe { objlen(l, 1) }
    };
    let Some(pushinteger) =
        load(&PUSHINTEGER).map(|p| unsafe { std::mem::transmute::<usize, LuaPushInteger>(p) })
    else {
        return 0;
    };
    unsafe { pushinteger(l, estimate as isize) };
    1
}

unsafe fn count_table_entries(l: LuaState) -> usize {
    let (Some(pushnil), Some(next), Some(settop)) = (
        load(&PUSHNIL).map(|p| unsafe { std::mem::transmute::<usize, LuaPushNil>(p) }),
        load(&NEXT).map(|p| unsafe { std::mem::transmute::<usize, LuaNext>(p) }),
        load(&SETTOP).map(|p| unsafe { std::mem::transmute::<usize, LuaSetTop>(p) }),
    ) else {
        return 0;
    };
    unsafe { pushnil(l) };
    let mut count = 0usize;
    while unsafe { next(l, 1) } != 0 {
        count += 1;
        unsafe { settop(l, -2) };
        if count >= MAX_TABLE_COUNT {
            break;
        }
    }
    count
}

/// 测试用：当前是否已预热。
pub fn api_ready() -> bool {
    [
        &GETFIELD,
        &SETFIELD,
        &SETTOP,
        &PUSHCCLOSURE,
        &TYPE,
        &OBJLEN,
        &PUSHNIL,
        &NEXT,
        &PUSHINTEGER,
        &GETTOP,
    ]
    .iter()
    .all(|slot| load(slot).is_some())
}

/// 测试用：直接调用替代体（不经引擎钩子）。
///
/// # Safety
/// `l` 必须是一个仍存活的 LuaJIT state。
pub unsafe fn call_replacement_for_test(l: LuaState) {
    unsafe { replacement_register_debug_getsize(l) };
}

/// 测试用：直接调用 `ds_debug_getsize`。
///
/// # Safety
/// `l` 必须是一个仍存活的 LuaJIT state。
pub unsafe fn call_getsize_for_test(l: LuaState) -> c_int {
    unsafe { ds_debug_getsize(l) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libloading::Library;
    use std::ffi::CString;
    use std::path::PathBuf;
    use std::sync::Mutex;

    const LUA_GLOBALSINDEX: c_int = -10002;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    type NewState = unsafe extern "C" fn() -> LuaState;
    type OpenLibs = unsafe extern "C" fn(LuaState);
    type LoadBuffer = unsafe extern "C" fn(LuaState, *const c_char, usize, *const c_char) -> c_int;
    type Pcall = unsafe extern "C" fn(LuaState, c_int, c_int, c_int) -> c_int;
    type GetField = unsafe extern "C" fn(LuaState, c_int, *const c_char);
    type LuaTypeFn = unsafe extern "C" fn(LuaState, c_int) -> c_int;
    type SetField = unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int;
    type SetTop = unsafe extern "C" fn(LuaState, c_int);
    type PushInteger = unsafe extern "C" fn(LuaState, isize);
    type ToInteger = unsafe extern "C" fn(LuaState, c_int) -> isize;
    type CreateTable = unsafe extern "C" fn(LuaState, c_int, c_int);
    type Close = unsafe extern "C" fn(LuaState);

    fn artifact() -> Option<PathBuf> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/libluajit-p1a.so");
        path.exists().then_some(path)
    }

    fn cs(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    struct Jit {
        _lib: Library,
        l: LuaState,
        getfield: GetField,
        lua_type: LuaTypeFn,
        setfield: SetField,
        settop: SetTop,
        pushinteger: PushInteger,
        tointeger: ToInteger,
        createtable: CreateTable,
        loadbuffer: LoadBuffer,
        pcall: Pcall,
        close: Close,
    }

    impl Jit {
        fn new() -> Option<Self> {
            let path = artifact()?;
            let lib = unsafe { Library::new(&path) }.ok()?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    *unsafe { lib.get::<$ty>($name) }.ok()?
                };
            }
            let newstate = sym!(b"luaL_newstate\0", NewState);
            let openlibs = sym!(b"luaL_openlibs\0", OpenLibs);
            let getfield = sym!(b"lua_getfield\0", GetField);
            let lua_type = sym!(b"lua_type\0", LuaTypeFn);
            let setfield = sym!(b"lua_setfield\0", SetField);
            let settop = sym!(b"lua_settop\0", SetTop);
            let pushinteger = sym!(b"lua_pushinteger\0", PushInteger);
            let tointeger = sym!(b"lua_tointeger\0", ToInteger);
            let createtable = sym!(b"lua_createtable\0", CreateTable);
            let loadbuffer = sym!(b"luaL_loadbuffer\0", LoadBuffer);
            let pcall = sym!(b"lua_pcall\0", Pcall);
            let close = sym!(b"lua_close\0", Close);
            let l = unsafe { newstate() };
            if l.is_null() {
                return None;
            }
            unsafe { openlibs(l) };
            let resolver = |name: &str| -> Option<usize> {
                let cname = CString::new(name).ok()?;
                let p =
                    unsafe { lib.get::<unsafe extern "C" fn()>(cname.as_bytes_with_nul()) }.ok()?;
                Some(*p as *const () as usize)
            };
            if let Err(e) = prime_api_with(resolver) {
                eprintln!("skip: hotfix API not fully exported: {e}");
                unsafe { close(l) };
                return None;
            }
            Some(Self {
                _lib: lib,
                l,
                getfield,
                lua_type,
                setfield,
                settop,
                pushinteger,
                tointeger,
                createtable,
                loadbuffer,
                pcall,
                close,
            })
        }
    }

    impl Drop for Jit {
        fn drop(&mut self) {
            unsafe { (self.close)(self.l) };
        }
    }

    #[test]
    fn replacement_registers_public_api_getsize() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(jit) = Jit::new() else {
            eprintln!("skip: artifacts/libluajit-p1a.so missing");
            return;
        };
        unsafe {
            call_replacement_for_test(jit.l);
            let debug = cs("debug");
            let getsize = cs("getsize");
            (jit.getfield)(jit.l, LUA_GLOBALSINDEX, debug.as_ptr());
            let ty = (jit.lua_type)(jit.l, -1);
            assert_eq!(ty, LUA_TTABLE, "debug is not a table");
            (jit.getfield)(jit.l, -1, getsize.as_ptr());
            let ty = (jit.lua_type)(jit.l, -1);
            assert_eq!(ty, 6, "getsize is not a function"); // LUA_TFUNCTION
            (jit.settop)(jit.l, 0);
        }
    }

    #[test]
    fn getsize_counts_table_entries_without_gc_access() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(jit) = Jit::new() else {
            eprintln!("skip: artifacts/libluajit-p1a.so missing");
            return;
        };
        unsafe {
            (jit.createtable)(jit.l, 0, 0);
            for (i, key) in ["a", "b", "c"].iter().enumerate() {
                let k = cs(key);
                (jit.pushinteger)(jit.l, i as isize);
                (jit.setfield)(jit.l, -2, k.as_ptr());
            }
            let n = call_getsize_for_test(jit.l);
            assert_eq!(n, 1);
            assert_eq!((jit.tointeger)(jit.l, -1), 3);
            (jit.settop)(jit.l, 0);
        }
    }

    #[test]
    fn getsize_is_callable_from_lua_and_returns_number() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(jit) = Jit::new() else {
            eprintln!("skip: artifacts/libluajit-p1a.so missing");
            return;
        };
        unsafe {
            call_replacement_for_test(jit.l);
            let src = b"return debug.getsize({a=1,b=2,c=3})";
            let name = cs("@getsize");
            let st = (jit.loadbuffer)(jit.l, src.as_ptr().cast(), src.len(), name.as_ptr());
            assert_eq!(st, 0, "loadbuffer failed");
            let st = (jit.pcall)(jit.l, 0, 1, 0);
            assert_eq!(st, 0, "pcall failed");
            assert_eq!((jit.tointeger)(jit.l, -1), 3);
            (jit.settop)(jit.l, 0);
        }
    }

    #[test]
    fn missing_api_prevents_priming() {
        let err = prime_api_with(|_| None).expect_err("must fail");
        assert!(err.contains("lua_getfield"), "{err}");
    }
}
