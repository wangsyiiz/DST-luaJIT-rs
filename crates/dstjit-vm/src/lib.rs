//! VM 接管：anchor（`lua_newstate`）→ API 表 → `ReplaceApis`（启动时装一次，不热切换）。
//! 对应上游 `plugins/plugin_core_vm/game/*`（`docs/03-injection.md` §5）。
pub mod anchor;
pub mod hotfix;
pub mod lua_api;
pub mod puc_dump;
pub mod replace;
pub mod seams;
pub mod state;
pub mod state_create;

pub use hotfix::{
    HotfixOutcome, api_ready as hotfix_api_ready, install_hotfixes, prime_api as prime_hotfix_api,
};
pub use lua_api::is_lua_api_name;
pub use replace::{
    ReplaceError, ReplaceOutcome, plan_apis, replace_apis, replace_apis_with_table,
    replacement_stub,
};
pub use seams::{
    EmptyApiTable, HookHandle, HookInstall, HookInstaller, LuaApiTable, UnsupportedInstaller,
};
pub use state::VmKind;
pub use state_create::{
    CloseStateForCurrentVm, CreateStateForCurrentVm, ExecErrorSlotStatus, LuaAlloc, LuaState,
    OpenLibsForCurrentVm, VmConfig, VmInitOutcome, close_state, create_state_for_current_vm,
    current_kind, fallback_reason, force_game, gettop, init, publish_execution_error_storage,
    read_version, resolve_api, set_native_lua_close, vm_fingerprint,
};
