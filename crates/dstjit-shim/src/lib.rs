//! 壳：`lib64/libInjector.so`（Linux，`LD_PRELOAD`）。
//!
//! 职责只有一件：加载真身并调 `HookStartupEntry`（`docs/03-injection.md` §8.1）。
//! 真身路径：`DSTJIT_HOST` 环境变量，默认 `./lib64/libInjectorHost.so`。

use std::ffi::{CString, c_char, c_int};

type HookStartupEntryFn = unsafe extern "C" fn() -> bool;

unsafe extern "C" fn bootstrap() -> c_int {
    let path = std::env::var("DSTJIT_HOST")
        .unwrap_or_else(|_| "./lib64/libInjectorHost.so".to_string());
    let Ok(cpath) = CString::new(path.clone()) else {
        return 1;
    };
    let handle = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if handle.is_null() {
        eprintln!("[dstjit-shim] dlopen 失败: {path}");
        return 1;
    }
    let sym = unsafe { libc::dlsym(handle, c"HookStartupEntry".as_ptr()) };
    if sym.is_null() {
        eprintln!("[dstjit-shim] 缺导出 HookStartupEntry: {path}");
        return 1;
    }
    let f: HookStartupEntryFn = unsafe { std::mem::transmute(sym) };
    let ok = unsafe { f() };
    if ok { 0 } else { 1 }
}

/// 谁调它都行：这里给一个普通符号，方便 `LD_PRELOAD` + 手工验证。
#[unsafe(no_mangle)]
pub extern "C" fn dstjit_shim_bootstrap() -> c_int {
    unsafe { bootstrap() }
}

// 进程加载本 .so 时自动跑一次（等价上游 stub 的静态初始化器）。
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: unsafe extern "C" fn() -> c_int = { unsafe extern "C" fn init() -> c_int { bootstrap() } init };

#[allow(dead_code)]
fn _assert_c_char(_: *const c_char) {}
