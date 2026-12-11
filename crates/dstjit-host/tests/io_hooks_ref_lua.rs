//! 10c S3：用官方 PUC Lua 5.1 参考库（`artifacts/liblua51ref-gcc9.so`）验证
//! `require` 钩子的身份不变、重定向、一层替换、失败安全与装钩失败路径。

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::OnceLock;

use dstjit_compat::io_redirect::{LuaRedirectApi, RelocationTable};
use dstjit_host::io_hooks::{InstallTargets, IoHookContext, install};

type LuaState = c_void;
const LUA_GLOBALSINDEX: c_int = -10002;

struct Api {
    newstate: unsafe extern "C" fn() -> *mut LuaState,
    openlibs: unsafe extern "C" fn(*mut LuaState),
    loadstring: unsafe extern "C" fn(*mut LuaState, *const c_char) -> c_int,
    pcall: unsafe extern "C" fn(*mut LuaState, c_int, c_int, c_int) -> c_int,
    tolstring: unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char,
    pushstring: unsafe extern "C" fn(*mut LuaState, *const c_char) -> *const c_char,
    replace: unsafe extern "C" fn(*mut LuaState, c_int) -> c_int,
    getfield: unsafe extern "C" fn(*mut LuaState, c_int, *const c_char),
    settop: unsafe extern "C" fn(*mut LuaState, c_int),
    tocfunction: unsafe extern "C" fn(*mut LuaState, c_int) -> *mut c_void,
    pushcclosure:
        unsafe extern "C" fn(*mut LuaState, unsafe extern "C" fn(*mut LuaState) -> c_int, c_int),
    setfield: unsafe extern "C" fn(*mut LuaState, c_int, *const c_char),
    close: unsafe extern "C" fn(*mut LuaState),
}

unsafe fn sym<T: Copy>(handle: *mut c_void, name: &str) -> T {
    let cname = CString::new(name).unwrap();
    let ptr = unsafe { libc::dlsym(handle, cname.as_ptr()) };
    assert!(!ptr.is_null(), "缺少符号 {name}");
    unsafe { std::mem::transmute_copy(&ptr) }
}

unsafe fn load_api(handle: *mut c_void) -> Api {
    unsafe {
        Api {
            newstate: sym(handle, "luaL_newstate"),
            openlibs: sym(handle, "luaL_openlibs"),
            loadstring: sym(handle, "luaL_loadstring"),
            pcall: sym(handle, "lua_pcall"),
            tolstring: sym(handle, "lua_tolstring"),
            pushstring: sym(handle, "lua_pushstring"),
            replace: sym(handle, "lua_replace"),
            getfield: sym(handle, "lua_getfield"),
            settop: sym(handle, "lua_settop"),
            tocfunction: sym(handle, "lua_tocfunction"),
            pushcclosure: sym(handle, "lua_pushcclosure"),
            setfield: sym(handle, "lua_setfield"),
            close: sym(handle, "lua_close"),
        }
    }
}

type Tolstring = unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char;
type Pushstring = unsafe extern "C" fn(*mut LuaState, *const c_char) -> *const c_char;

static FAKE_API: OnceLock<(Tolstring, Pushstring)> = OnceLock::new();

/// 测试用 `kleiloadlua`：返回 `"K:<第 1 参>"`，用来验证与 require 共用的重定向策略。
unsafe extern "C" fn fake_kleiloadlua(l: *mut LuaState) -> c_int {
    let (tolstring, pushstring) = *FAKE_API.get().expect("fake api");
    let ptr = unsafe { tolstring(l, 1, std::ptr::null_mut()) };
    let name = if ptr.is_null() {
        "nil".to_string()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    };
    let out = CString::new(format!("K:{name}")).unwrap();
    unsafe { pushstring(l, out.as_ptr()) };
    1
}

unsafe fn register_kleiloadlua(api: &Api, l: *mut LuaState) -> usize {
    unsafe { (api.pushcclosure)(l, fake_kleiloadlua, 0) };
    let name = CString::new("kleiloadlua").unwrap();
    unsafe { (api.setfield)(l, LUA_GLOBALSINDEX, name.as_ptr()) };
    unsafe { (api.getfield)(l, LUA_GLOBALSINDEX, name.as_ptr()) };
    let addr = unsafe { (api.tocfunction)(l, -1) } as usize;
    unsafe { (api.settop)(l, -2) };
    addr
}

unsafe fn take_top_string(api: &Api, l: *mut LuaState) -> String {
    let ptr = unsafe { (api.tolstring)(l, -1, std::ptr::null_mut()) };
    let text = if ptr.is_null() {
        "nil".to_string()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    };
    unsafe { (api.settop)(l, -2) };
    text
}

/// 执行一段 Lua 代码，返回唯一结果（数字会被转成字符串）；出错返回错误串。
unsafe fn eval(api: &Api, l: *mut LuaState, code: &str) -> Result<String, String> {
    let c = CString::new(code).unwrap();
    if unsafe { (api.loadstring)(l, c.as_ptr()) } != 0 {
        return Err(unsafe { take_top_string(api, l) });
    }
    if unsafe { (api.pcall)(l, 0, 1, 0) } != 0 {
        return Err(unsafe { take_top_string(api, l) });
    }
    Ok(unsafe { take_top_string(api, l) })
}

unsafe fn new_state(api: &Api) -> *mut LuaState {
    let l = unsafe { (api.newstate)() };
    assert!(!l.is_null(), "luaL_newstate failed");
    unsafe { (api.openlibs)(l) };
    l
}

unsafe fn require_cfunction(api: &Api, l: *mut LuaState) -> usize {
    let name = CString::new("require").unwrap();
    unsafe { (api.getfield)(l, LUA_GLOBALSINDEX, name.as_ptr()) };
    let f = unsafe { (api.tocfunction)(l, -1) } as usize;
    unsafe { (api.settop)(l, -2) };
    f
}

fn identity_script() -> &'static str {
    r#"
local n = 0
for i = 1, 16 do
  if debug.getupvalue(require, i) ~= nil then n = i end
end
return debug.getinfo(require, 'S').what .. '|' .. tostring(require) .. '|' .. n
"#
}

fn write_file(path: &Path, body: &str) {
    std::fs::write(path, body).expect("write lua file");
}

#[test]
fn require_hook_identity_relocation_and_fail_safe() {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so");
    if !lib.exists() {
        eprintln!("skip: {} missing", lib.display());
        return;
    }
    let lib_c = CString::new(lib.to_str().unwrap()).unwrap();
    let handle = unsafe { libc::dlopen(lib_c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    assert!(!handle.is_null(), "dlopen 失败");
    let api = unsafe { load_api(handle) };

    // --- 1) 身份不变：同一 state，钩前/钩后都要一致 ---
    let l = unsafe { new_state(&api) };
    let before = unsafe { eval(&api, l, identity_script()) }.expect("identity before");
    assert!(before.starts_with("C|"), "what 不是 C: {before}");
    assert!(before.ends_with("|0"), "C 函数 upvalue 数应为 0: {before}");

    let target = unsafe { require_cfunction(&api, l) };
    assert!(target != 0, "require 不是 C 函数");

    let redirect_api = LuaRedirectApi {
        tolstring: api.tolstring,
        pushstring: api.pushstring,
        replace: api.replace,
    };
    let mut table = RelocationTable::default();
    table.insert("a.lua", "b.lua");
    let ctx: &'static IoHookContext = Box::leak(Box::new(IoHookContext::new(redirect_api, table)));
    let report = install(
        ctx,
        InstallTargets {
            require: Some(target),
            kleiloadlua: None,
        },
    );
    assert!(
        report.require.as_ref().unwrap().is_ok(),
        "装钩失败: {:?}",
        report.require
    );

    let after = unsafe { eval(&api, l, identity_script()) }.expect("identity after");
    assert_eq!(before, after, "钩前/钩后 require 身份必须完全一致");
    unsafe { (api.close)(l) };

    // --- 2) 重定向 / 一层替换 / 失败安全 ---
    let tmp = std::env::temp_dir().join(format!(
        "dstjit-s3-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for dir in ["a", "b", "c"] {
        std::fs::create_dir_all(tmp.join(dir)).expect("mkdir");
    }
    // require("a.lua") 会把 "." 换成目录分隔符：a/lua.lua；require("a") 则是 a.lua。
    write_file(&tmp.join("a").join("lua.lua"), "return 1\n");
    write_file(&tmp.join("b").join("lua.lua"), "return 2\n");
    write_file(&tmp.join("c").join("lua.lua"), "return 3\n");
    write_file(&tmp.join("a.lua"), "return 10\n");
    write_file(&tmp.join("b.lua"), "return 20\n");
    write_file(&tmp.join("c.lua"), "return 30\n");
    let path_setup = format!(
        "package.path = [[{}/?.lua]] .. ';' .. package.path",
        tmp.display()
    );

    let run = |pairs: &[(&str, &str)], name: &str| -> Result<String, String> {
        ctx.set_relocations(RelocationTable::from_pairs(
            pairs
                .iter()
                .map(|(from, to)| ((*from).to_string(), (*to).to_string())),
        ));
        unsafe {
            let l = new_state(&api);
            eval(&api, l, &path_setup).expect("package.path");
            let code = format!("return require({name:?})");
            let out = eval(&api, l, &code);
            (api.close)(l);
            out
        }
    };

    // 未配置：行为不变。
    assert_eq!(run(&[], "a.lua").unwrap(), "1");
    // a.lua -> b.lua：返回 b 的 2。
    assert_eq!(run(&[("a.lua", "b.lua")], "a.lua").unwrap(), "2");
    // 未配置的名字仍走原生。
    assert_eq!(run(&[("a.lua", "b.lua")], "c.lua").unwrap(), "3");
    // 一层替换：a -> b，不会再 b -> c。
    assert_eq!(run(&[("a", "b"), ("b", "c")], "a").unwrap(), "20");
    // 不存在的目标：原生 module-not-found，不 panic。
    let err = run(&[("d", "missing")], "d").unwrap_err();
    assert!(
        err.contains("not found") || err.contains("module"),
        "期望原生 module 错误，实际: {err}"
    );
    // 进程/库状态仍可用。
    assert_eq!(run(&[], "c.lua").unwrap(), "3");

    // --- 3) kleiloadlua：与 require 共用同一策略（一个假 C 函数做靶子）---
    let _ = FAKE_API.set((api.tolstring, api.pushstring));
    let lk = unsafe { new_state(&api) };
    let fake_addr = unsafe { register_kleiloadlua(&api, lk) };
    assert!(fake_addr != 0, "kleiloadlua 不是 C 函数");
    let klei_report = install(
        ctx,
        InstallTargets {
            require: None,
            kleiloadlua: Some(fake_addr),
        },
    );
    assert!(
        klei_report.kleiloadlua.as_ref().unwrap().is_ok(),
        "kleiloadlua 装钩失败: {:?}",
        klei_report.kleiloadlua
    );
    ctx.set_relocations(RelocationTable::from_pairs([(
        "a.lua".to_string(),
        "b.lua".to_string(),
    )]));
    assert_eq!(
        unsafe { eval(&api, lk, r#"return kleiloadlua("a.lua")"#) }.unwrap(),
        "K:b.lua"
    );
    ctx.set_relocations(RelocationTable::default());
    assert_eq!(
        unsafe { eval(&api, lk, r#"return kleiloadlua("a.lua")"#) }.unwrap(),
        "K:a.lua"
    );
    unsafe { (api.close)(lk) };

    // --- 4) 装钩失败：只读 MAP_SHARED 页（mprotect 被拒）⇒ Err，不 panic ---
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let code_path = tmp.join("ro-code.bin");
    let mut buf = vec![0u8; page];
    buf[..5].copy_from_slice(&[0xf3, 0x0f, 0x1e, 0xfa, 0xc3]); // endbr64; ret
    std::fs::write(&code_path, &buf).expect("write ro code");
    let file = OpenOptions::new()
        .read(true)
        .open(&code_path)
        .expect("open ro code");
    let map = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            page,
            libc::PROT_READ,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    assert_ne!(map, libc::MAP_FAILED, "mmap ro code failed");
    let bad = map as usize;
    let bad_report = install(
        ctx,
        InstallTargets {
            require: Some(bad),
            kleiloadlua: None,
        },
    );
    assert!(
        bad_report.require.as_ref().unwrap().is_err(),
        "只读映射上装钩必须失败: {:?}",
        bad_report.require
    );
    unsafe { libc::munmap(map, page) };
    drop(file);
    let _ = std::fs::remove_dir_all(&tmp);
}
