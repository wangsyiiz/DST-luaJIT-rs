//! detour：5 字节 `E9` 直跳 + 近地址中继页池（x64 相对跳转 ±2GB）。
//! 上游 `util/FastHook`（`docs/fast-hook.md`）。
pub mod patch;
pub mod relay;
pub mod trampoline;

pub use patch::{HookError, Installed, install, uninstall};
pub use trampoline::decode_len;

#[cfg(test)]
mod tests;
