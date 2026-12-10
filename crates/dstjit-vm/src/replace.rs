//! `ReplaceApis`：启动时一次性把游戏 Lua API 的**函数体**改写到我们的分派。
//!
//! 与上游一致的三条硬规矩（`GameLuaContextGame.cpp:380-437`）：
//! 1. 钩的是函数体入口，不是导出槽指针 —— 直调也要被接管；
//! 2. 槽里要写回 trampoline，供"调原生"；
//! 3. anchor（`lua_newstate`）语义特殊，独立处理。

use dstjit_hook::HookError;
use dstjit_sig::SignatureDb;

use crate::state::VmKind;

#[derive(Debug, Default)]
pub struct ReplaceOutcome {
    pub replaced: usize,
    pub failed: Vec<(String, String)>,
}

/// TODO: 按签名库逐个安装；失败要能整体回滚（上游 `ResetApis`，`GameLuaContextGame.cpp:419-455`）。
pub fn replace_apis(
    _db: &SignatureDb,
    _base: u64,
    _vm: VmKind,
) -> Result<ReplaceOutcome, HookError> {
    Err(HookError::Todo("vm::replace_apis"))
}
