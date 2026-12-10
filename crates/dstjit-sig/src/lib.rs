//! 签名：ELF 解析 → 导出枚举 → 模式扫描 → 签名库(JSON) → 运行时地址。
//! 对应上游 `SignatureProvider/` + `FunctionRelocation/`（`docs/02-modules.md`）。
pub mod db;
pub mod elf;
pub mod fde;
pub mod pattern;
pub mod reloc;
pub mod verify;

pub use db::{Anchor, DEFINITION_REVISION, FORMAT_VERSION, How, SignatureDb, Symbol, SymbolEntry};
pub use fde::FuncRanges;
pub use pattern::Pattern;
pub use verify::{VerifyReport, verify_binary};

/// 唯一目标模块（Linux x64 专服）。
pub const TARGET_SERVER_MODULE: &str = "dontstarve_dedicated_server_nullrenderer_x64";
