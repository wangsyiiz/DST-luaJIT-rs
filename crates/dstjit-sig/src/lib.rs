//! 签名：ELF 解析 → 导出枚举 → 模式扫描 → 签名库(JSON) → 运行时地址。
//! 对应上游 `SignatureProvider/` + `FunctionRelocation/`（`docs/02-modules.md`）。
pub mod clues;
pub mod db;
pub mod discover;
pub mod elf;
pub mod engine;
pub mod exec_error;
pub mod fde;
pub mod features;
pub mod func_table;
pub mod hotfix;
pub mod io_hijack_sig;
pub mod pattern;
pub mod reloc;
pub mod verify;

pub use clues::{ClueEntry, CluesFile, Resolved, SizeRange, TextIndex, resolve};
pub use db::{
    Anchor, DEFINITION_REVISION, FORMAT_VERSION, Hotfix, How, SignatureDb, Symbol, SymbolEntry,
    merge_engine_entries_from_baseline, merge_engine_entries_from_baseline_json,
};
pub use discover::{Analysis, AnchorSig, EngineMeta, SignatureV2, SymbolSig, verify};
pub use engine::{EngineOptions, EngineReport, EngineSymbol};
pub use exec_error::{
    EXECUTION_ERROR, ExecutionErrorStorage, LocatedExecutionError, decode_execution_error_storage,
    locate_execution_error,
};
pub use fde::FuncRanges;
pub use features::{Features, Image};
pub use func_table::{FuncSpan, FunctionTable};
pub use hotfix::{LocatedHotfix, locate_hotfixes};
pub use io_hijack_sig::{
    KLEILOADLUA_CFUNC, LocatedIoHijack, REQUIRE_CFUNC, SCRIPTS_ZIP, locate_io_hijack,
    locate_hotfix_entry, locate_scripts_zip_string, merge_hotfixes_into_db,
};
pub use pattern::Pattern;
pub use verify::{VerifyReport, verify_binary};

/// 唯一目标模块（Linux x64 专服）。
pub const TARGET_SERVER_MODULE: &str = "dontstarve_dedicated_server_nullrenderer_x64";
