//! 签名：ELF 解析 → 导出枚举 → 模式扫描 → 签名库(JSON) → 运行时地址。
//! 对应上游 `SignatureProvider/` + `FunctionRelocation/`（`docs/02-modules.md`）。
pub mod clues;
pub mod db;
pub mod discover;
pub mod elf;
pub mod engine;
pub mod fde;
pub mod features;
pub mod func_table;
pub mod pattern;
pub mod reloc;

pub use clues::{ClueEntry, CluesFile, Resolved, SizeRange, TextIndex, resolve};
pub use db::{SignatureDb, SymbolEntry};
pub use discover::{Analysis, AnchorSig, EngineMeta, SignatureV2, SymbolSig, verify};
pub use engine::{EngineOptions, EngineReport, EngineSymbol};
pub use fde::FuncRanges;
pub use features::{Features, Image};
pub use func_table::{FuncSpan, FunctionTable};
pub use pattern::Pattern;
