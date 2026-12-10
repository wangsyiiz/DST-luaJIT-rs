//! trampoline：让"要调原生"的路径绕过我们自己的替换。
//!
//! 上游做法：hook 装好后把导出槽里的指针换成这里的 trampoline
//! （`GameLuaContextGame.cpp:430-437` 的 `*api = original`）。
//!
//! TODO: 真正生成 trampoline（复制被覆盖的指令 + 跳回 target+N）。

use crate::HookError;

pub fn build(_target: usize, _overwritten: usize) -> Result<usize, HookError> {
    Err(HookError::Todo("trampoline::build"))
}
