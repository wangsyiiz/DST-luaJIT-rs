//! VM anchor：只装一次、语义单一（我们不做热切换，见 `docs/04-rust-port.md` 决策记录）。
//!
//! 语义：任何经由 anchor 的 `lua_newstate(f, ud)` 都由我们决定返回哪种 state；
//! 原生入口保存在 `native_new_state`，选 PUC 时经它调用。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};

pub type LuaNewStateFn =
    unsafe extern "C" fn(f: Option<unsafe extern "C" fn(*mut libc::c_void, *mut libc::c_void, usize, usize) -> *mut libc::c_void>, ud: *mut libc::c_void) -> *mut libc::c_void;

static NATIVE: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
static INSTALLED: OnceLock<()> = OnceLock::new();

pub fn installed() -> bool {
    INSTALLED.get().is_some()
}

pub fn set_native_new_state(f: LuaNewStateFn) {
    NATIVE.store(f as *mut (), Ordering::Release);
    let _ = INSTALLED.set(());
}

pub fn native_new_state() -> Option<LuaNewStateFn> {
    let p = NATIVE.load(Ordering::Acquire);
    if p.is_null() {
        None
    } else {
        Some(unsafe { std::mem::transmute::<*mut (), LuaNewStateFn>(p) })
    }
}
