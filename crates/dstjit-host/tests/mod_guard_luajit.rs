//! Encrypted-mod PROTO_NOJIT hook test against the real LuaJIT artifact.
//!
//! Verifies that `kleiloadlua` returning a chunk from an encrypted mod runs
//! with PROTO_NOJIT (no trace is recorded for a hot loop), while a normal mod
//! still JIT-compiles. Also exercises the reference heuristic on disk.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;

use dstjit_compat::io_redirect::{LuaModGuardApi, LuaRedirectApi, RelocationTable};
use dstjit_host::io_hooks::{InstallTargets, IoHookContext, install};

type LuaState = c_void;
const LUA_GLOBALSINDEX: c_int = -10002;

#[derive(Clone, Copy)]
struct Api {
    newstate: unsafe extern "C" fn() -> *mut LuaState,
    openlibs: unsafe extern "C" fn(*mut LuaState),
    loadstring: unsafe extern "C" fn(*mut LuaState, *const c_char) -> c_int,
    loadbuffer:
        unsafe extern "C" fn(*mut LuaState, *const c_char, usize, *const c_char) -> c_int,
    pcall: unsafe extern "C" fn(*mut LuaState, c_int, c_int, c_int) -> c_int,
    tolstring: unsafe extern "C" fn(*mut LuaState, c_int, *mut usize) -> *const c_char,
    tonumber: unsafe extern "C" fn(*mut LuaState, c_int) -> f64,
    pushstring: unsafe extern "C" fn(*mut LuaState, *const c_char) -> *const c_char,
    pushcclosure:
        unsafe extern "C" fn(*mut LuaState, unsafe extern "C" fn(*mut LuaState) -> c_int, c_int),
    setfield: unsafe extern "C" fn(*mut LuaState, c_int, *const c_char),
    getfield: unsafe extern "C" fn(*mut LuaState, c_int, *const c_char),
    settop: unsafe extern "C" fn(*mut LuaState, c_int),
    tocfunction: unsafe extern "C" fn(*mut LuaState, c_int) -> *mut c_void,
    replace: unsafe extern "C" fn(*mut LuaState, c_int) -> c_int,
    lua_type: unsafe extern "C" fn(*mut LuaState, c_int) -> c_int,
    lua_jit_setmode: unsafe extern "C" fn(*mut LuaState, c_int, c_int) -> c_int,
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
            loadbuffer: sym(handle, "luaL_loadbuffer"),
            pcall: sym(handle, "lua_pcall"),
            tolstring: sym(handle, "lua_tolstring"),
            tonumber: sym(handle, "lua_tonumber"),
            pushstring: sym(handle, "lua_pushstring"),
            pushcclosure: sym(handle, "lua_pushcclosure"),
            setfield: sym(handle, "lua_setfield"),
            getfield: sym(handle, "lua_getfield"),
            settop: sym(handle, "lua_settop"),
            tocfunction: sym(handle, "lua_tocfunction"),
            replace: sym(handle, "lua_replace"),
            lua_type: sym(handle, "lua_type"),
            lua_jit_setmode: sym(handle, "luaJIT_setmode"),
            close: sym(handle, "lua_close"),
        }
    }
}

static FAKE_API: OnceLock<Api> = OnceLock::new();

/// 假 `kleiloadlua`：忽略文件名，返回一个带热循环的 chunk。
unsafe extern "C" fn fake_kleiloadlua(l: *mut LuaState) -> c_int {
    let api = FAKE_API.get().expect("api");
    const SRC: &[u8] = b"local s = 0 for i = 1, 200000 do s = s + i end return s";
    let status = unsafe {
        (api.loadbuffer)(
            l,
            SRC.as_ptr().cast::<c_char>(),
            SRC.len(),
            c"=fake-mod-chunk".as_ptr(),
        )
    };
    assert_eq!(status, 0, "loadbuffer failed");
    1
}

fn take_string(api: &Api, l: *mut LuaState) -> String {
    let ptr = unsafe { (api.tolstring)(l, -1, std::ptr::null_mut()) };
    let text = if ptr.is_null() {
        "<nil>".into()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    };
    unsafe { (api.settop)(l, -2) };
    text
}

unsafe fn eval(api: &Api, l: *mut LuaState, code: &str) -> Result<f64, String> {
    let c = CString::new(code).unwrap();
    if unsafe { (api.loadstring)(l, c.as_ptr()) } != 0 {
        return Err(take_string(api, l));
    }
    if unsafe { (api.pcall)(l, 0, 1, 0) } != 0 {
        return Err(take_string(api, l));
    }
    let n = unsafe { (api.tonumber)(l, -1) };
    unsafe { (api.settop)(l, -2) };
    if n.is_finite() { Ok(n) } else { Ok(f64::NAN) }
}

fn lua_script(filename: &str) -> String {
    format!(
        r#"
jit.flush()
_G.__dstjit_traces = 0
local f = kleiloadlua("{filename}")
local ok, err = pcall(f)
if not ok then error(err, 0) end
return _G.__dstjit_traces
"#
    )
}

#[test]
fn encrypted_mod_chunk_gets_proto_nojit() {
    let Some(lib) = [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/libluajit-p1a-p4-p6a.so"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/libluajit-p3.so"),
    ]
    .into_iter()
    .find(|p| p.exists())
    else {
        eprintln!("skip: artifacts libluajit missing");
        return;
    };
    let lib_c = CString::new(lib.to_str().unwrap()).unwrap();
    let handle = unsafe { libc::dlopen(lib_c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    assert!(!handle.is_null(), "dlopen 失败");
    let api = unsafe { load_api(handle) };
    FAKE_API.set(api).ok();

    let l = unsafe { (api.newstate)() };
    assert!(!l.is_null());
    unsafe { (api.openlibs)(l) };

    // 临时 mods 目录：normal 正常，encrypted 单行超长。
    let top = std::env::temp_dir().join(format!(
        "dstjit-modguard-it-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let data = top.join("data");
    let normal = top.join("mods/normal");
    let encrypted = top.join("mods/encrypted");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&normal).unwrap();
    std::fs::create_dir_all(&encrypted).unwrap();
    std::fs::write(normal.join("modmain.lua"), "local x = 1\n").unwrap();
    std::fs::write(
        encrypted.join("modworldgenmain.lua"),
        "x".repeat(4096) + "\n",
    )
    .unwrap();

    // 注册假 kleiloadlua，取它的 C 函数地址作为 hook 目标。
    unsafe {
        (api.pushcclosure)(l, fake_kleiloadlua, 0);
        let name = CString::new("kleiloadlua").unwrap();
        (api.setfield)(l, LUA_GLOBALSINDEX, name.as_ptr());
        (api.getfield)(l, LUA_GLOBALSINDEX, name.as_ptr());
    }
    let target = unsafe { (api.tocfunction)(l, -1) } as usize;
    unsafe { (api.settop)(l, -2) };
    assert_ne!(target, 0, "kleiloadlua 不是 C 函数");

    // 安装 trace 计数回调（在 hook 之前；不影响 C 函数身份）。
    let setup = r#"
jit.attach(function(what) if what == "start" then _G.__dstjit_traces = _G.__dstjit_traces + 1 end end, "trace")
"#;
    let c = CString::new(setup).unwrap();
    assert_eq!(unsafe { (api.loadstring)(l, c.as_ptr()) }, 0);
    assert_eq!(unsafe { (api.pcall)(l, 0, 0, 0) }, 0);

    let redirect_api = LuaRedirectApi {
        tolstring: api.tolstring,
        pushstring: api.pushstring,
        replace: api.replace,
    };
    let guard_api = LuaModGuardApi {
        lua_type: api.lua_type,
        lua_jit_setmode: api.lua_jit_setmode,
    };
    let ctx: &'static IoHookContext =
        Box::leak(Box::new(IoHookContext::new(redirect_api, RelocationTable::default())));
    assert!(ctx.enable_mod_guard_with_base(guard_api, data.clone()));
    let report = install(
        ctx,
        InstallTargets {
            require: None,
            kleiloadlua: Some(target),
        },
    );
    assert!(
        report.kleiloadlua.as_ref().unwrap().is_ok(),
        "kleiloadlua hook failed: {:?}",
        report.kleiloadlua
    );

    // 对照组：普通 mod 的热循环仍会被 JIT 编译出 trace。
    let normal_traces = unsafe { eval(&api, l, &lua_script("../mods/normal/modmain.lua")) }
        .expect("normal eval");
    assert!(
        normal_traces >= 1.0,
        "normal mod should produce traces, got {normal_traces}"
    );

    // 加密 mod：hook 后 chunk 被设 PROTO_NOJIT，热循环不产生 trace。
    let enc_traces =
        unsafe { eval(&api, l, &lua_script("../mods/encrypted/modworldgenmain.lua")) }
            .expect("encrypted eval");
    assert_eq!(
        enc_traces, 0.0,
        "encrypted mod chunk must not JIT compile, got {enc_traces} traces"
    );

    unsafe { (api.close)(l) };
    let _ = std::fs::remove_dir_all(&top);
}
