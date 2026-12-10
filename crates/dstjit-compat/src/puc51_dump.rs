//! PUC 5.1 字节码桥。
//!
//! 上游：L0 发布 `ds_lua_puc51_dump` 服务（`DontStarveInjector.cpp:390`），
//! VM 侧填 `lj_ds_puc_dump` 槽；缺服务 = mod 的 `string.dump` 静默变 LuaJIT 字节码（不可接受）。
//!
//! 我们：宿主侧提供 dump 服务，VM 侧（LuaJIT 补丁）调用同名槽。

use std::sync::OnceLock;

use dstjit_common::Error;

/// dump 出来的字节（Lua 5.1 头 `\x1bLua` + 原型）。
pub struct DumpedChunk {
    pub bytes: Vec<u8>,
}

pub type DumpFn = unsafe extern "C" fn(
    l: *mut libc::c_void,
    func_index: i32,
    strip: i32,
    out: *mut DumpedChunk,
) -> i32;

static DUMP: OnceLock<DumpFn> = OnceLock::new();

pub fn publish(f: DumpFn) -> bool {
    DUMP.set(f).is_ok()
}

pub fn available() -> bool {
    DUMP.get().is_some()
}

/// TODO: 真正实现 = 把 LuaJIT 的原型树转写成 5.1 的 `Proto` 二进制格式
/// （上游在 luajit fork 里做了这件事，见 `docs/05-anchors.md`）。
///
/// 契约：未实现必须返回 `Err(todo)`，绝不 panic（panic 跨 FFI 是 UB）。
pub fn dump_not_implemented() -> Result<DumpedChunk, Error> {
    Err(Error::todo("puc51_dump::dump"))
}
