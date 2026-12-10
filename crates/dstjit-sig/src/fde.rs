//! `.eh_frame` FDE 枚举：函数入口/范围表。
//!
//! CFI 本体交给 `gimli` 解析；`.eh_frame_hdr` 的二分查找表单独解码，
//! `entry_of` 先用 hdr 里的已排序入口做 predecessor 查找，再用 FDE 范围确认。

use std::path::Path;

use gimli::{BaseAddresses, CieOrFde, EhFrame, LittleEndian, UnwindSection};
use goblin::elf::Elf;

use dstjit_common::Error;

/// 已排序的 `(start, end)` 函数范围表。
#[derive(Debug, Clone, Default)]
pub struct FuncRanges {
    sorted: Vec<(u64, u64)>,
    hdr_starts: Vec<u64>,
    fde_count: usize,
    cie_count: usize,
    hdr_count: Option<usize>,
}

impl FuncRanges {
    pub fn parse_elf(path: &Path) -> Result<Self, Error> {
        let bytes = std::fs::read(path)?;
        let elf = Elf::parse(&bytes)
            .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
        let section = |name: &str| {
            elf.section_headers.iter().find(|sh| {
                elf.shdr_strtab
                    .get_at(sh.sh_name)
                    .is_some_and(|n| n == name)
            })
        };
        let eh = section(".eh_frame")
            .ok_or_else(|| Error::Other(format!(".eh_frame 缺失: {}", path.display())))?;
        let start = eh.sh_offset as usize;
        let end = start
            .checked_add(eh.sh_size as usize)
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| Error::Other(".eh_frame 越界（文件被截断？）".into()))?;
        let eh_data = &bytes[start..end];

        let mut bases = BaseAddresses::default().set_eh_frame(eh.sh_addr);
        if let Some(hdr) = section(".eh_frame_hdr") {
            bases = bases.set_eh_frame_hdr(hdr.sh_addr);
        }
        if let Some(text) = section(".text") {
            bases = bases.set_text(text.sh_addr);
        }
        if let Some(got) = section(".got") {
            bases = bases.set_got(got.sh_addr);
        }

        let mut eh_frame = EhFrame::new(eh_data, LittleEndian);
        eh_frame.set_address_size(8);
        let mut sorted = Vec::new();
        let mut cie_count = 0usize;
        let mut iter = eh_frame.entries(&bases);
        loop {
            let entry = iter
                .next()
                .map_err(|e| Error::Other(format!("解析 .eh_frame 失败: {e}")))?;
            let Some(entry) = entry else { break };
            match entry {
                CieOrFde::Cie(_) => cie_count += 1,
                CieOrFde::Fde(partial) => {
                    let fde = partial
                        .parse(|section, bases, offset| section.cie_from_offset(bases, offset))
                        .map_err(|e| Error::Other(format!("解析 FDE 失败: {e}")))?;
                    let fstart = fde.initial_address();
                    let flen = fde.len();
                    if flen > 0 {
                        sorted.push((fstart, fstart.saturating_add(flen)));
                    }
                }
            }
        }
        sorted.sort_unstable();
        sorted.dedup_by_key(|r| r.0);
        if sorted.is_empty() {
            return Err(Error::Other(".eh_frame 中没有可用的 FDE".into()));
        }

        let hdr_starts = section(".eh_frame_hdr")
            .and_then(|hdr| parse_hdr_starts(&bytes, hdr))
            .map(|(starts, _)| starts);
        let fde_count = sorted.len();
        Ok(Self {
            sorted,
            hdr_starts: hdr_starts.clone().unwrap_or_default(),
            fde_count,
            cie_count,
            hdr_count: hdr_starts.map(|s| s.len()),
        })
    }

    pub fn ranges(&self) -> &[(u64, u64)] {
        &self.sorted
    }

    pub fn range_of(&self, entry: u64) -> Option<(u64, u64)> {
        let i = self.sorted.binary_search_by_key(&entry, |r| r.0).ok()?;
        Some(self.sorted[i])
    }

    /// 命中地址 → 所在函数起点；不在任何 FDE 范围内返回 `None`。
    pub fn entry_of(&self, addr: u64) -> Option<u64> {
        if !self.hdr_starts.is_empty() {
            let i = self.hdr_starts.partition_point(|&s| s <= addr);
            if i > 0 {
                let start = self.hdr_starts[i - 1];
                if let Some((s, e)) = self.range_of(start)
                    && s <= addr
                    && addr < e
                {
                    return Some(s);
                }
            }
        }
        let i = self.sorted.partition_point(|r| r.0 <= addr);
        if i == 0 {
            return None;
        }
        let (s, e) = self.sorted[i - 1];
        (addr < e).then_some(s)
    }

    pub fn fde_count(&self) -> usize {
        self.fde_count
    }

    pub fn cie_count(&self) -> usize {
        self.cie_count
    }

    pub fn hdr_count(&self) -> Option<usize> {
        self.hdr_count
    }
}

fn read_uint(b: &[u8], p: &mut usize, n: usize) -> Option<u64> {
    if *p + n > b.len() {
        return None;
    }
    let mut v = 0u64;
    for i in 0..n {
        v |= (b[*p + i] as u64) << (8 * i);
    }
    *p += n;
    Some(v)
}

fn uleb(b: &[u8], p: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let byte = *b.get(*p)?;
        *p += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

fn sleb(b: &[u8], p: &mut usize) -> Option<i64> {
    let mut v = 0i64;
    let mut shift = 0;
    loop {
        let byte = *b.get(*p)?;
        *p += 1;
        v |= ((byte & 0x7f) as i64) << shift;
        shift += 7;
        if byte & 0x80 == 0 || shift > 63 {
            if shift < 64 && byte & 0x40 != 0 {
                v |= -1i64 << shift;
            }
            return Some(v);
        }
    }
}

fn decode_ptr(b: &[u8], p: &mut usize, enc: u8, field_vaddr: u64, hdr_vaddr: u64) -> Option<u64> {
    if enc == 0xff {
        return None;
    }
    let fmt = enc & 0x0f;
    let raw: i128 = match fmt {
        0x00 => read_uint(b, p, 8)? as i128,
        0x01 => uleb(b, p)? as i128,
        0x02 => read_uint(b, p, 2)? as i128,
        0x03 => read_uint(b, p, 4)? as i128,
        0x04 => read_uint(b, p, 8)? as i128,
        0x09 => sleb(b, p)? as i128,
        0x0a => (read_uint(b, p, 2)? as u16 as i16) as i128,
        0x0b => (read_uint(b, p, 4)? as u32 as i32) as i128,
        0x0c => (read_uint(b, p, 8)? as i64) as i128,
        _ => return None,
    };
    let base = match enc & 0x70 {
        0x00 => 0i128,
        0x10 => field_vaddr as i128,
        0x30 => hdr_vaddr as i128,
        _ => return None,
    };
    Some((base + raw) as u64)
}

fn parse_hdr_starts(bytes: &[u8], hdr: &goblin::elf::SectionHeader) -> Option<(Vec<u64>, u64)> {
    let start = hdr.sh_offset as usize;
    let end = start.checked_add(hdr.sh_size as usize)?;
    let data = bytes.get(start..end)?;
    if data.len() < 4 || data[0] != 1 {
        return None;
    }
    let (enc_ptr, enc_count, enc_table) = (data[1], data[2], data[3]);
    let mut p = 4usize;
    let _eh_ptr = decode_ptr(data, &mut p, enc_ptr, hdr.sh_addr + 4, hdr.sh_addr)?;
    let count_fv = hdr.sh_addr + p as u64;
    let count = decode_ptr(data, &mut p, enc_count, count_fv, hdr.sh_addr)?;
    let mut starts = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let fv = hdr.sh_addr + p as u64;
        let init = decode_ptr(data, &mut p, enc_table, fv, hdr.sh_addr)?;
        let fde_fv = hdr.sh_addr + p as u64;
        let _fde = decode_ptr(data, &mut p, enc_table, fde_fv, hdr.sh_addr)?;
        starts.push(init);
    }
    starts.sort_unstable();
    starts.dedup();
    Some((starts, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_own_binary_and_looks_up_entries() {
        let exe = std::env::current_exe().unwrap();
        let ranges = FuncRanges::parse_elf(&exe).expect("测试二进制应有 .eh_frame");
        assert!(ranges.fde_count() > 0);
        let (start, end) = ranges.ranges()[0];
        assert_eq!(ranges.entry_of(start), Some(start));
        assert_eq!(ranges.entry_of(start + 1), Some(start));
        assert!(end > start);
        assert_eq!(ranges.entry_of(0), None);
    }

    #[test]
    fn missing_and_non_elf_are_errors() {
        assert!(FuncRanges::parse_elf(Path::new("/no/such/file")).is_err());
        let path = std::env::temp_dir().join(format!("dstjit-fde-not-elf-{}", std::process::id()));
        std::fs::write(&path, b"not an elf").unwrap();
        let err = FuncRanges::parse_elf(&path);
        let _ = std::fs::remove_file(&path);
        assert!(err.is_err());
    }
}
