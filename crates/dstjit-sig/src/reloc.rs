//! 偏移 → 运行时地址，含"软匹配"思路（上游 `docs/function-relocation-match-v2.md`）。
//!
//! 原则：解析失败必须 **fail-closed**（返回 None），由宿主决定退回 PUC，绝不让服起不来。

use crate::SignatureDb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub addr: u64,
    /// 是否来自 rva 精确命中（false = 模式扫描回退）
    pub exact: bool,
}

pub fn resolve(db: &SignatureDb, base: u64, name: &str) -> Option<Resolved> {
    db.resolve(base, name).map(|addr| Resolved { addr, exact: true })
}
