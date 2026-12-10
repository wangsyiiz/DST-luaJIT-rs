//! 建 state 时选择 VM：`jit` 走 LuaJIT 的 `luaL_newstate`，`game` 走 anchor 缓存的 trampoline。
//! 上游 `VmSwitch.cpp:241 CreateLuaStateForCurrentVm`。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmKind {
    Jit,
    Game,
}

impl From<dstjit_common::GameLuaType> for VmKind {
    fn from(t: dstjit_common::GameLuaType) -> Self {
        match t {
            dstjit_common::GameLuaType::Jit => Self::Jit,
            dstjit_common::GameLuaType::Game => Self::Game,
        }
    }
}
