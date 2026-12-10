//! VM 接管：anchor（`lua_newstate`）→ API 表 → `ReplaceApis`（启动时装一次，不热切换）。
//! 对应上游 `plugins/plugin_core_vm/game/*`（`docs/03-injection.md` §5）。
pub mod anchor;
pub mod lua_api;
pub mod replace;
pub mod state;

pub use lua_api::is_lua_api_name;
pub use replace::{replace_apis, ReplaceOutcome};
pub use state::VmKind;
