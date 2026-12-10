//! FunctionTable：线性 CFG 预扫 + FDE 剪切/替换后的函数表。
//!
//! CFG 的作用是给出“可能的函数/基本块边界”；最终以 `.eh_frame` FDE 为准
//! （CFG 在第一个 RET 后就断了，会丢掉错误分支/cold 段）。输出升序、无重叠。

use std::path::Path;

use goblin::elf::Elf;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind};

use dstjit_common::Error;

use crate::fde::FuncRanges;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FuncSpan {
    pub address: u64,
    pub size: u64,
}

impl FuncSpan {
    pub fn end(&self) -> u64 {
        self.address.saturating_add(self.size)
    }
}

#[derive(Debug, Clone)]
pub struct FunctionTable {
    spans: Vec<FuncSpan>,
    cfg_span_count: usize,
    fde_count: usize,
    covered_text: u64,
    text_size: u64,
}

impl FunctionTable {
    pub fn parse_elf(path: &Path) -> Result<Self, Error> {
        let bytes = std::fs::read(path)?;
        let elf = Elf::parse(&bytes)
            .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
        let text = elf
            .section_headers
            .iter()
            .find(|sh| {
                elf.shdr_strtab
                    .get_at(sh.sh_name)
                    .is_some_and(|n| n == ".text")
            })
            .ok_or_else(|| Error::Other(format!("缺少 .text: {}", path.display())))?;
        let (ts, te) = (text.sh_addr, text.sh_addr + text.sh_size);

        // 1) 线性 CFG 预扫：收集分支目标、CALL 返回点、RET/JMP 后边界。
        let mut boundaries = std::collections::BTreeSet::new();
        boundaries.insert(ts);
        boundaries.insert(te);
        let start = text.sh_offset as usize;
        let end = start
            .checked_add(text.sh_size as usize)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| Error::Other(".text 越界（文件截断？）".into()))?;
        let code = &bytes[start..end];
        let mut dec = Decoder::with_ip(64, code, ts, DecoderOptions::NONE);
        let mut insn = Instruction::default();
        while dec.can_decode() {
            let ip = dec.ip();
            dec.decode_out(&mut insn);
            if insn.is_invalid() {
                continue;
            }
            let next = ip + insn.len() as u64;
            if insn.op_count() > 0 && insn.op_kind(0) == OpKind::NearBranch64 {
                let t = insn.near_branch64();
                if (ts..te).contains(&t) {
                    boundaries.insert(t);
                }
            }
            // CFG 基本块边界：CALL/Jcc 有 fallthrough；RET/JMP 终止当前块。
            if insn.mnemonic() == Mnemonic::Call || insn.is_jcc_short_or_near() {
                boundaries.insert(next);
            }
            if matches!(
                insn.mnemonic(),
                Mnemonic::Ret | Mnemonic::Jmp | Mnemonic::Iret
            ) {
                boundaries.insert(next);
            }
        }
        let boundaries: Vec<u64> = boundaries.into_iter().collect();
        let cfg_span_count = boundaries.len().saturating_sub(1);

        // 2) FDE 剪切/替换 CFG span：FDE 是最终函数边界。
        let ranges = FuncRanges::parse_elf(path)?;
        let mut spans: Vec<FuncSpan> = ranges
            .ranges()
            .iter()
            .filter(|(s, e)| *e > *s && (*s >= ts || *e <= te))
            .map(|(s, e)| FuncSpan {
                address: *s,
                size: e - s,
            })
            .collect();
        spans.sort_by_key(|s| s.address);
        spans.dedup_by_key(|s| s.address);
        for w in spans.windows(2) {
            if w[0].end() > w[1].address {
                return Err(Error::Other(format!(
                    "FDE 重叠: {:#x}..{:#x} 与 {:#x}",
                    w[0].address,
                    w[0].end(),
                    w[1].address
                )));
            }
        }
        let covered_text = text_coverage(&spans, ts, te);
        Ok(Self {
            spans,
            cfg_span_count,
            fde_count: ranges.fde_count(),
            covered_text,
            text_size: te - ts,
        })
    }

    pub fn spans(&self) -> &[FuncSpan] {
        &self.spans
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    pub fn cfg_span_count(&self) -> usize {
        self.cfg_span_count
    }

    pub fn fde_count(&self) -> usize {
        self.fde_count
    }

    pub fn coverage(&self) -> f64 {
        if self.text_size == 0 {
            0.0
        } else {
            self.covered_text as f64 / self.text_size as f64
        }
    }

    /// 命中地址 → 所在函数（二分）；不在任何 span 内返回 None。
    pub fn containing(&self, addr: u64) -> Option<FuncSpan> {
        let i = self.spans.partition_point(|s| s.address <= addr);
        if i == 0 {
            return None;
        }
        let s = self.spans[i - 1];
        (addr < s.end()).then_some(s)
    }

    pub fn entry_of(&self, addr: u64) -> Option<u64> {
        self.containing(addr).map(|s| s.address)
    }
}

fn text_coverage(spans: &[FuncSpan], ts: u64, te: u64) -> u64 {
    let mut covered = 0u64;
    let mut cur = ts;
    for s in spans {
        let a = s.address.max(ts);
        let b = s.end().min(te);
        if b <= a {
            continue;
        }
        if a > cur {
            covered += b - a;
        } else {
            covered += b - cur.max(a);
        }
        cur = cur.max(b);
    }
    covered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_binary_table_is_sorted_non_overlapping_and_containing_works() {
        let exe = std::env::current_exe().unwrap();
        let t = FunctionTable::parse_elf(&exe).expect("测试二进制应有 FDE");
        assert!(!t.is_empty());
        assert_eq!(t.len(), t.fde_count());
        for w in t.spans().windows(2) {
            assert!(w[0].address < w[1].address);
            assert!(w[0].end() <= w[1].address, "span 重叠");
        }
        let s = t.spans()[0];
        assert_eq!(t.containing(s.address).map(|x| x.address), Some(s.address));
        assert_eq!(
            t.containing(s.end() - 1).map(|x| x.address),
            Some(s.address)
        );
        assert!(
            t.containing(s.end()).is_none()
                || t.containing(s.end()).map(|x| x.address) != Some(s.address)
        );
        assert!(t.coverage() >= 0.0);
    }
}
