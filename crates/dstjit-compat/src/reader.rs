//! `load(reader)` 的 PUC 语义。
//!
//! 事实（上游实测，`docs/dst-protected-mod-luajit-masking.md` §3.4/§8.3）：
//! 首调即返回 nil 的 reader，PUC 5.1 **调用两次**，纯 LuaJIT 只调一次；
//! 受保护 mod 的自校验壳依赖这个副作用。
//!
//! 我们：在 VM 侧（lexer 首次 EOF 后）补一次 reader 调用 —— 对应上游宏
//! `LJ_DS_PUC51_LOAD_EOF_RETRY`。

/// 一次 load 里的 reader 调用计数（仅用于自测/断言）。
#[derive(Debug, Default, Clone, Copy)]
pub struct ReaderStats {
    pub calls: u32,
    pub eof_seen_at: Option<u32>,
}

impl ReaderStats {
    pub fn record(&mut self, payload: Option<&[u8]>) {
        self.calls += 1;
        if payload.is_none() && self.eof_seen_at.is_none() {
            self.eof_seen_at = Some(self.calls);
        }
    }

    /// PUC 语义要求：首次 EOF 之后必须再调一次（总调用数 ≥ EOF 位置 + 1）。
    pub fn satisfies_puc_semantics(&self) -> bool {
        match self.eof_seen_at {
            None => true,
            Some(n) => self.calls > n,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eof_needs_one_more_call() {
        let mut s = ReaderStats::default();
        s.record(None);
        assert!(!s.satisfies_puc_semantics());
        s.record(None);
        assert!(s.satisfies_puc_semantics());
    }
}
