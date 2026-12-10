//! 目标/参考侧同构特征：strings / imms / internal+external calls / size。
//!
//! 只反汇编前 `min(size,256)` 字节；特征提取不依赖符号表。

use std::collections::BTreeSet;
use std::path::Path;

use goblin::elf::{Elf, section_header};
use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

use dstjit_common::Error;

use crate::func_table::{FuncSpan, FunctionTable};

#[derive(Debug, Clone)]
pub struct Section {
    pub name: String,
    pub addr: u64,
    pub off: u64,
    pub size: u64,
    pub flags: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Features {
    pub strings: BTreeSet<String>,
    pub imms: BTreeSet<i64>,
    pub calls_internal: BTreeSet<u64>,
    pub calls_external: BTreeSet<u64>,
    pub size: u64,
}

pub struct Image {
    pub bytes: Vec<u8>,
    pub sections: Vec<Section>,
    pub table: FunctionTable,
}

impl Image {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let bytes = std::fs::read(path)?;
        let elf = Elf::parse(&bytes)
            .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
        let mut sections = Vec::new();
        for sh in &elf.section_headers {
            if sh.sh_size == 0 {
                continue;
            }
            let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("").to_string();
            sections.push(Section {
                name,
                addr: sh.sh_addr,
                off: sh.sh_offset,
                size: sh.sh_size,
                flags: sh.sh_flags,
            });
        }
        let table = FunctionTable::parse_elf(path)?;
        Ok(Self {
            bytes,
            sections,
            table,
        })
    }

    pub fn bytes_at(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let s = self.section_at(addr)?;
        let off = s.off.checked_add(addr - s.addr)? as usize;
        self.bytes.get(off..off.checked_add(len)?)
    }

    pub fn section_at(&self, addr: u64) -> Option<&Section> {
        self.sections
            .iter()
            .find(|s| s.addr <= addr && addr < s.addr + s.size)
    }

    pub fn is_executable(&self, addr: u64) -> bool {
        self.section_at(addr)
            .is_some_and(|s| s.flags & u64::from(section_header::SHF_EXECINSTR) != 0)
    }

    pub fn in_module(&self, addr: u64) -> bool {
        self.section_at(addr).is_some()
    }

    pub fn cstr_at(&self, addr: u64) -> Option<String> {
        let s = self.section_at(addr)?;
        if s.flags & u64::from(section_header::SHF_EXECINSTR) != 0 {
            return None;
        }
        let off = (s.off + (addr - s.addr)) as usize;
        let rest = self.bytes.get(off..)?;
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let s = String::from_utf8_lossy(&rest[..end]).to_string();
        if s.chars()
            .all(|c| c == '\n' || c == '\t' || (' '..='~').contains(&c))
        {
            Some(s)
        } else {
            None
        }
    }

    pub fn function_bytes(&self, entry: u64) -> Option<&[u8]> {
        let s = self.table.containing(entry)?;
        let len = s.size.min(256) as usize;
        self.bytes_at(entry, len)
    }

    pub fn feature_at(&self, entry: u64) -> Option<Features> {
        let span = self.table.containing(entry)?;
        if span.address != entry {
            return None;
        }
        let size = span.size;
        let len = size.min(256) as usize;
        let code = self.bytes_at(entry, len)?;
        Some(extract_features(self, code, entry, size))
    }
}

pub fn extract_features(image: &Image, code: &[u8], entry: u64, size: u64) -> Features {
    let mut f = Features {
        size,
        ..Default::default()
    };
    let mut dec = Decoder::with_ip(64, code, entry, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    while dec.can_decode() {
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            continue;
        }
        if insn.is_ip_rel_memory_operand() {
            let t = insn.ip_rel_memory_address();
            if let Some(s) = image.cstr_at(t) {
                f.strings.insert(s);
            }
        }
        for i in 0..insn.op_count() {
            let v = match insn.op_kind(i) {
                OpKind::Immediate8 => insn.immediate8() as i8 as i64,
                OpKind::Immediate8to16 => insn.immediate8to16() as i64,
                OpKind::Immediate8to32 => insn.immediate8to32() as i64,
                OpKind::Immediate8to64 => insn.immediate8to64(),
                OpKind::Immediate16 => insn.immediate16() as i16 as i64,
                OpKind::Immediate32 => insn.immediate32() as i32 as i64,
                OpKind::Immediate32to64 => insn.immediate32to64(),
                OpKind::Immediate64 => insn.immediate64() as i64,
                OpKind::Memory if insn.memory_base() != Register::None => {
                    insn.memory_displacement64() as i64
                }
                _ => continue,
            };
            if v.unsigned_abs() < 0x10000 || (0..=8).contains(&v) {
                f.imms.insert(v);
            }
        }
        if insn.mnemonic() == iced_x86::Mnemonic::Call
            && insn.op_count() > 0
            && insn.op_kind(0) == OpKind::NearBranch64
        {
            let t = insn.near_branch64();
            if image.in_module(t) {
                f.calls_internal.insert(t);
            } else {
                f.calls_external.insert(t);
            }
        }
    }
    f
}

impl Features {
    pub fn jaccard_strings(&self, other: &Self) -> f64 {
        ratio(&self.strings, &other.strings)
    }

    pub fn jaccard_imms(&self, other: &Self) -> f64 {
        let a = self
            .imms
            .iter()
            .map(|v| *v as i128)
            .collect::<BTreeSet<_>>();
        let b = other
            .imms
            .iter()
            .map(|v| *v as i128)
            .collect::<BTreeSet<_>>();
        ratio(&a, &b)
    }
}

fn ratio<T: Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> f64 {
    if a.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    inter / a.len() as f64
}

/// 用于 flatten1：参考侧 callees 名称 → 目标侧内部调用地址。
pub fn flatten_call_targets(image: &Image, calls: &BTreeSet<u64>) -> Vec<FuncSpan> {
    calls
        .iter()
        .filter_map(|a| image.table.containing(*a))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_binary_features_do_not_panic() {
        let exe = std::env::current_exe().unwrap();
        let img = Image::load(&exe).unwrap();
        let s = img.table.spans()[0];
        let f = img.feature_at(s.address).expect("首函数应有特征");
        assert_eq!(f.size, s.size);
    }
}
