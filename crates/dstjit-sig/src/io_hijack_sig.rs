//! 10c S1：io_hijack 三条签名的**定位**（只定位/签名，不实现 hook）。
//!
//! 三条都按地标/表驱动，目标 `rva` 由地标反推，pattern 由函数入口字节生成
//! （RIP 相对位移与直接 call/jmp 的 rel32 通配）。运行期不依赖写死的 RVA。
//!
//! - `injector.scripts_zip`：`.rodata` 唯一 `"DEV=databundles/scripts.zip\0"`；
//!   其 xref 所在 FDE 函数引用 ≥6 个 `DEV=databundles/*.zip`，且调用点第 3 实参为 1。
//!   签名条目定位**该函数入口**；字符串 VA（运行期原地改写目标）在报告里给出。
//! - `lua.require_cfunc`：先按 `"package"`/`"loaded"`/`"preload"` 定位 `luaopen_package`，
//!   再读它装载的 `luaL_Reg` 表，取 `name=="require"` 的函数指针。
//! - `lua.kleiloadlua_cfunc`：先查 `base_funcs`/`ll_funcs`/`pk_funcs` 等静态 luaL_Reg 表；
//!   本 build 不在任何表里，改由 `lua_pushcclosure` + `lua_setfield(GLOBALSINDEX,"kleiloadlua")`
//!   这一真实注册地标取函数指针。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use goblin::elf::Elf;
use goblin::elf::program_header::PT_LOAD;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use dstjit_common::{Error, SignatureError};

use crate::db::{Hotfix, How, SignatureDb};
use crate::fde::FuncRanges;
use crate::hotfix::vaddr_to_file_offset;
use crate::pattern::Pattern;

pub const SCRIPTS_ZIP: &str = "injector.scripts_zip";
pub const REQUIRE_CFUNC: &str = "lua.require_cfunc";
pub const KLEILOADLUA_CFUNC: &str = "lua.kleiloadlua_cfunc";

/// `LUA_GLOBALSINDEX`（Lua 5.1 伪索引）。
const LUA_GLOBALSINDEX: i32 = -10002;

/// 一条 landmark 定位结果的完整证据。
#[derive(Debug, Clone)]
pub struct LocatedIoHijack {
    pub name: String,
    /// 签名条目定位到的 FDE 函数入口（模块内 RVA）。
    pub rva: u64,
    /// 相对 rva 的 pattern（`??` 通配）。
    pub pattern: String,
    /// 运行期真正要用的数据地址（仅 `injector.scripts_zip` 有：字符串常量 VA）。
    pub string_va: Option<u64>,
    /// 证据/依据（landmark/表地址/计数）。
    pub evidence: String,
    /// 置信度：高 / 中。
    pub confidence: &'static str,
}

impl LocatedIoHijack {
    pub fn to_hotfix(&self) -> Hotfix {
        Hotfix {
            rva: format!("{:#x}", self.rva),
            pattern: self.pattern.clone(),
            pattern_offset: 0,
            how: How::Landmark,
        }
    }
}

fn sig_err(msg: impl Into<String>) -> Error {
    Error::Signature(SignatureError::PatternMismatch(msg.into()))
}

fn section_index(elf: &Elf<'_>, name: &str) -> Option<usize> {
    elf.section_headers
        .iter()
        .position(|sh| elf.shdr_strtab.get_at(sh.sh_name) == Some(name))
}

fn section_view<'a>(bytes: &'a [u8], elf: &Elf<'_>, name: &str) -> Result<(&'a [u8], u64), Error> {
    let idx = section_index(elf, name).ok_or_else(|| Error::Elf(format!("缺少 {name} 段")))?;
    let sh = &elf.section_headers[idx];
    let start = sh.sh_offset as usize;
    let end = start
        .checked_add(sh.sh_size as usize)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| Error::Elf(format!("{name} 段越界")))?;
    Ok((&bytes[start..end], sh.sh_addr))
}

fn in_load(elf: &Elf<'_>, va: u64) -> bool {
    elf.program_headers.iter().any(|ph| {
        ph.p_type == PT_LOAD && va >= ph.p_vaddr && va < ph.p_vaddr.saturating_add(ph.p_filesz)
    })
}

fn in_exec(elf: &Elf<'_>, va: u64) -> bool {
    elf.program_headers.iter().any(|ph| {
        ph.p_type == PT_LOAD
            && (ph.p_flags & 0x1) != 0
            && va >= ph.p_vaddr
            && va < ph.p_vaddr.saturating_add(ph.p_filesz)
    })
}

fn read_cstr(bytes: &[u8], elf: &Elf<'_>, va: u64, max: usize) -> Option<String> {
    if !in_load(elf, va) {
        return None;
    }
    let off = vaddr_to_file_offset(elf, va)?;
    let end = off.checked_add(max)?.min(bytes.len());
    let slice = bytes.get(off..end)?;
    let nul = slice.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&slice[..nul]).ok().map(str::to_string)
}

fn read_u64(bytes: &[u8], elf: &Elf<'_>, va: u64) -> Option<u64> {
    if !in_load(elf, va) {
        return None;
    }
    let off = vaddr_to_file_offset(elf, va)?;
    let raw = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes(raw.try_into().ok()?))
}

fn find_all(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    (0..=hay.len() - needle.len())
        .filter(|&i| &hay[i..i + needle.len()] == needle)
        .collect()
}

fn unique_rodata_string(bytes: &[u8], elf: &Elf<'_>, needle: &[u8]) -> Result<u64, Error> {
    let (ro, ro_va) = section_view(bytes, elf, ".rodata")?;
    let occ = find_all(ro, needle);
    if occ.len() != 1 {
        return Err(sig_err(format!(
            "字符串 {:?} 在 .rodata 命中 {} 处（要求唯一）",
            String::from_utf8_lossy(&needle[..needle.len().saturating_sub(1)]),
            occ.len()
        )));
    }
    Ok(ro_va + occ[0] as u64)
}

fn decode_range(
    bytes: &[u8],
    elf: &Elf<'_>,
    start: u64,
    end: u64,
) -> Result<Vec<Instruction>, Error> {
    let off = vaddr_to_file_offset(elf, start)
        .ok_or_else(|| Error::Elf(format!("0x{start:x} 不在任何 PT_LOAD 内")))?;
    let len = usize::try_from(end.saturating_sub(start))
        .map_err(|_| Error::Elf("代码范围过大".into()))?;
    let code = bytes
        .get(
            off..off
                .checked_add(len)
                .ok_or_else(|| Error::Elf("越界".into()))?,
        )
        .ok_or_else(|| Error::Elf("代码范围越过文件末尾".into()))?;
    let mut decoder = Decoder::with_ip(64, code, start, DecoderOptions::NONE);
    let mut out = Vec::new();
    while decoder.can_decode() {
        out.push(decoder.decode());
    }
    Ok(out)
}

fn lea_target(instr: &Instruction) -> Option<u64> {
    (instr.mnemonic() == Mnemonic::Lea && instr.is_ip_rel_memory_operand())
        .then(|| instr.ip_rel_memory_address())
}

fn is_direct_call(instr: &Instruction) -> bool {
    instr.mnemonic() == Mnemonic::Call && instr.op0_kind() == OpKind::NearBranch64
}

/// 解析 `.data.rel.ro`/`.rodata` 里的 `luaL_Reg` 表：`{name*, func*}` 对，
/// 以 `{NULL, NULL}` 结尾。PIE 的 `R_X86_64_RELATIVE` addend 已写进文件内容，
/// 所以直接读 8 字节指针即可。
fn parse_lua_reg_table(bytes: &[u8], elf: &Elf<'_>, va: u64) -> Option<Vec<(String, u64)>> {
    if !in_load(elf, va) {
        return None;
    }
    let mut entries = Vec::new();
    for i in 0..64u64 {
        let name_ptr = read_u64(bytes, elf, va.checked_add(i * 16)?)?;
        let func_ptr = read_u64(bytes, elf, va.checked_add(i * 16 + 8)?)?;
        if name_ptr == 0 {
            return (!entries.is_empty()).then_some(entries);
        }
        if func_ptr == 0 || !in_exec(elf, func_ptr) {
            return None;
        }
        let name = read_cstr(bytes, elf, name_ptr, 64)?;
        if name.is_empty() {
            return None;
        }
        entries.push((name, func_ptr));
    }
    None
}

/// 收集一个函数体里 `lea` 引用到的所有静态 `luaL_Reg` 表。
fn collect_reg_tables(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
    func: u64,
) -> Result<BTreeMap<u64, Vec<(String, u64)>>, Error> {
    let (_, end) = ranges
        .range_of(func)
        .ok_or_else(|| sig_err(format!("0x{func:x} 不是 FDE 函数入口")))?;
    let insns = decode_range(bytes, elf, func, end)?;
    let mut tables = BTreeMap::new();
    for ins in &insns {
        if let Some(va) = lea_target(ins)
            && let Some(entries) = parse_lua_reg_table(bytes, elf, va)
        {
            tables.insert(va, entries);
        }
    }
    Ok(tables)
}

fn format_pattern(pat: &[Option<u8>]) -> String {
    pat.iter()
        .map(|b| match b {
            Some(v) => format!("{v:02x}"),
            None => "??".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 从函数入口生成唯一 pattern：RIP 相对位移 / 直接 call/jmp rel32 通配。
fn unique_prologue_pattern(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
    entry: u64,
) -> Result<String, Error> {
    let (_, end) = ranges
        .range_of(entry)
        .ok_or_else(|| sig_err(format!("0x{entry:x} 不是 FDE 函数入口")))?;
    let scan_end = end.min(entry.saturating_add(0x100));
    let insns = decode_range(bytes, elf, entry, scan_end)?;
    let mut pat: Vec<Option<u8>> = Vec::new();
    for ins in &insns {
        let off = vaddr_to_file_offset(elf, ins.ip())
            .ok_or_else(|| Error::Elf(format!("0x{:x} 不在 PT_LOAD 内", ins.ip())))?;
        let raw = bytes
            .get(
                off..off
                    .checked_add(ins.len())
                    .ok_or_else(|| Error::Elf("越界".into()))?,
            )
            .ok_or_else(|| Error::Elf("指令越过文件末尾".into()))?;
        let mut chunk: Vec<Option<u8>> = raw.iter().copied().map(Some).collect();
        let rel32 = ins.is_ip_rel_memory_operand()
            || (matches!(ins.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
                && ins.op0_kind() == OpKind::NearBranch64);
        if rel32 && chunk.len() >= 4 {
            let n = chunk.len();
            for slot in &mut chunk[n - 4..] {
                *slot = None;
            }
        }
        pat.extend(chunk);
        if pat.len() >= 16 {
            let text = format_pattern(&pat);
            let hits = Pattern::parse(&text)?.find_all(bytes);
            if hits.len() == 1 && hits[0] == entry as usize {
                return Ok(text);
            }
        }
        if pat.len() >= 96 {
            break;
        }
    }
    Err(sig_err(format!(
        "0x{entry:x}: 入口前 96 字节内无法生成唯一 pattern"
    )))
}

fn locate_scripts_zip(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
) -> Result<LocatedIoHijack, Error> {
    let string_va = unique_rodata_string(bytes, elf, b"DEV=databundles/scripts.zip\0")?;
    let (text, text_va) = section_view(bytes, elf, ".text")?;
    let insns = decode_range(bytes, elf, text_va, text_va + text.len() as u64)?;

    let xrefs: Vec<&Instruction> = insns
        .iter()
        .filter(|ins| {
            lea_target(ins) == Some(string_va)
                && ins.op0_kind() == OpKind::Register
                && ins.op0_register() == Register::RSI
        })
        .collect();
    if xrefs.len() != 1 {
        return Err(sig_err(format!(
            "{SCRIPTS_ZIP}: 字符串 xref {} 处（要求 1）",
            xrefs.len()
        )));
    }
    let lea = xrefs[0];
    let xref_va = lea.ip();
    let func = ranges
        .entry_of(xref_va)
        .ok_or_else(|| sig_err(format!("{SCRIPTS_ZIP}: xref 不在任何 FDE 内")))?;
    let (_, func_end) = ranges
        .range_of(func)
        .ok_or_else(|| sig_err(format!("{SCRIPTS_ZIP}: 0x{func:x} 无 FDE")))?;
    let body = decode_range(bytes, elf, func, func_end)?;

    let mut bundles = BTreeSet::new();
    for ins in &body {
        if let Some(va) = lea_target(ins)
            && let Some(s) = read_cstr(bytes, elf, va, 128)
            && s.starts_with("DEV=databundles/")
            && s.ends_with(".zip")
        {
            bundles.insert(va);
        }
    }
    if bundles.len() < 6 {
        return Err(sig_err(format!(
            "{SCRIPTS_ZIP}: 引用者只含 {} 个 DEV=databundles/*.zip（要求 ≥6）",
            bundles.len()
        )));
    }

    let arg3_is_one = body.iter().any(|ins| {
        let ip = ins.ip();
        ip < xref_va
            && ip + ins.len() as u64 + 24 >= xref_va
            && ins.mnemonic() == Mnemonic::Mov
            && ins.op0_kind() == OpKind::Register
            && ins.op0_register() == Register::EDX
            && ins.op1_kind() == OpKind::Immediate32
            && ins.immediate32() == 1
    });
    if !arg3_is_one {
        return Err(sig_err(format!(
            "{SCRIPTS_ZIP}: 调用点前 24 字节内未见 `mov edx,1`（第 3 实参）"
        )));
    }
    let call_after = body
        .iter()
        .any(|ins| is_direct_call(ins) && ins.ip() > xref_va && ins.ip() <= xref_va + 16);
    if !call_after {
        return Err(sig_err(format!("{SCRIPTS_ZIP}: lea 后 16 字节内未见 call")));
    }

    let pattern = unique_prologue_pattern(bytes, elf, ranges, func)?;
    Ok(LocatedIoHijack {
        name: SCRIPTS_ZIP.to_string(),
        rva: func,
        pattern,
        string_va: Some(string_va),
        evidence: format!(
            "唯一字符串 VA 0x{string_va:x}；xref(lea rsi) 0x{xref_va:x} 位于 FDE 0x{func:x}..0x{func_end:x}；该函数引用 {} 个 DEV=databundles/*.zip；调用点前有 mov edx,1",
            bundles.len()
        ),
        confidence: "高",
    })
}

fn find_luaopen_package(bytes: &[u8], elf: &Elf<'_>, ranges: &FuncRanges) -> Result<u64, Error> {
    let s_pkg = unique_rodata_string(bytes, elf, b"package\0")?;
    let s_loaded = unique_rodata_string(bytes, elf, b"loaded\0")?;
    let s_preload = unique_rodata_string(bytes, elf, b"preload\0")?;
    let wanted: BTreeSet<u64> = [s_pkg, s_loaded, s_preload].into_iter().collect();

    let (text, text_va) = section_view(bytes, elf, ".text")?;
    let insns = decode_range(bytes, elf, text_va, text_va + text.len() as u64)?;
    let mut per_func: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for ins in &insns {
        if let Some(t) = lea_target(ins)
            && wanted.contains(&t)
            && let Some(f) = ranges.entry_of(ins.ip())
        {
            per_func.entry(f).or_default().insert(t);
        }
    }
    let mut cands: Vec<u64> = per_func
        .into_iter()
        .filter(|(_, s)| s.len() == wanted.len())
        .map(|(f, _)| f)
        .collect();
    if cands.len() != 1 {
        return Err(sig_err(format!(
            "luaopen_package 候选 {} 个（要求 1）",
            cands.len()
        )));
    }
    Ok(cands.remove(0))
}

fn locate_require(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
) -> Result<LocatedIoHijack, Error> {
    let pkg = find_luaopen_package(bytes, elf, ranges)?;
    let tables = collect_reg_tables(bytes, elf, ranges, pkg)?;
    let mut found: Option<(u64, u64)> = None;
    for (table_va, entries) in &tables {
        if let Some((_, func)) = entries.iter().find(|(n, _)| n == "require") {
            found = Some((*table_va, *func));
            break;
        }
    }
    let (table_va, func) = found.ok_or_else(|| {
        sig_err(format!(
            "{REQUIRE_CFUNC}: luaopen_package 0x{pkg:x} 装载的 luaL_Reg 表中没有 require"
        ))
    })?;
    if !in_exec(elf, func) {
        return Err(sig_err(format!(
            "{REQUIRE_CFUNC}: require 函数指针 0x{func:x} 不在 .text"
        )));
    }
    if ranges.entry_of(func) != Some(func) {
        return Err(sig_err(format!(
            "{REQUIRE_CFUNC}: 0x{func:x} 不是 FDE 函数入口"
        )));
    }
    let pattern = unique_prologue_pattern(bytes, elf, ranges, func)?;
    Ok(LocatedIoHijack {
        name: REQUIRE_CFUNC.to_string(),
        rva: func,
        pattern,
        string_va: None,
        evidence: format!(
            "luaopen_package FDE 0x{pkg:x}；luaL_Reg 表 0x{table_va:x} 含 require -> 0x{func:x}（FDE 入口）"
        ),
        confidence: "高",
    })
}

fn check_reg_tables(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
    func: u64,
    label: &str,
    checked: &mut Vec<String>,
    table_hit: &mut Option<(u64, u64)>,
) -> Result<(), Error> {
    let tables = collect_reg_tables(bytes, elf, ranges, func)?;
    for (va, entries) in &tables {
        checked.push(format!("{label}:0x{va:x}({})", entries.len()));
        if let Some((_, f)) = entries.iter().find(|(n, _)| n == "kleiloadlua") {
            *table_hit = Some((*va, *f));
        }
    }
    Ok(())
}

fn locate_kleiloadlua(
    bytes: &[u8],
    elf: &Elf<'_>,
    ranges: &FuncRanges,
    db: &SignatureDb,
) -> Result<LocatedIoHijack, Error> {
    let string_va = unique_rodata_string(bytes, elf, b"kleiloadlua\0")?;

    // 1) 先查静态 luaL_Reg 表：base_funcs（luaopen_base）与 package 的两张表。
    let mut checked: Vec<String> = Vec::new();
    let mut table_hit: Option<(u64, u64)> = None;
    if let Ok(g_va) = unique_rodata_string(bytes, elf, b"_G\0")
        && let Ok((text, text_va)) = section_view(bytes, elf, ".text")
        && let Ok(insns) = decode_range(bytes, elf, text_va, text_va + text.len() as u64)
    {
        let mut bases: BTreeSet<u64> = BTreeSet::new();
        for ins in &insns {
            if lea_target(ins) == Some(g_va)
                && let Some(f) = ranges.entry_of(ins.ip())
            {
                bases.insert(f);
            }
        }
        for f in bases {
            check_reg_tables(
                bytes,
                elf,
                ranges,
                f,
                "luaopen_base",
                &mut checked,
                &mut table_hit,
            )?;
        }
    }
    if let Ok(pkg) = find_luaopen_package(bytes, elf, ranges) {
        check_reg_tables(
            bytes,
            elf,
            ranges,
            pkg,
            "luaopen_package",
            &mut checked,
            &mut table_hit,
        )?;
    }
    if let Some((table_va, func)) = table_hit
        && ranges.entry_of(func) == Some(func)
    {
        let pattern = unique_prologue_pattern(bytes, elf, ranges, func)?;
        return Ok(LocatedIoHijack {
            name: KLEILOADLUA_CFUNC.to_string(),
            rva: func,
            pattern,
            string_va: None,
            evidence: format!("luaL_Reg 表 0x{table_va:x} 含 kleiloadlua -> 0x{func:x}"),
            confidence: "高",
        });
    }

    // 2) 不在任何静态表：用真实注册地标 pushcclosure + setfield(GLOBALSINDEX, "kleiloadlua")。
    let pushc = symbol_rva(db, "lua_pushcclosure")?;
    let setf = symbol_rva(db, "lua_setfield")?;
    let (text, text_va) = section_view(bytes, elf, ".text")?;
    let insns = decode_range(bytes, elf, text_va, text_va + text.len() as u64)?;
    let mut funcs: BTreeSet<u64> = BTreeSet::new();
    let mut sites: Vec<u64> = Vec::new();

    for (i, ins) in insns.iter().enumerate() {
        if lea_target(ins) != Some(string_va)
            || ins.op0_kind() != OpKind::Register
            || ins.op0_register() != Register::RDX
        {
            continue;
        }
        let lea_ip = ins.ip();
        let win_start = lea_ip.saturating_sub(48);
        let win_end = lea_ip + 24;
        let win = decode_range(bytes, elf, win_start, win_end)?;

        let has_globals = win.iter().any(|w| {
            w.ip() < lea_ip
                && w.mnemonic() == Mnemonic::Mov
                && w.op0_kind() == OpKind::Register
                && w.op0_register() == Register::ESI
                && w.op1_kind() == OpKind::Immediate32
                && w.immediate32() as i32 == LUA_GLOBALSINDEX
        });
        let has_setfield = win
            .iter()
            .any(|w| w.ip() > lea_ip && is_direct_call(w) && w.near_branch64() == setf);
        if !has_globals || !has_setfield {
            continue;
        }

        // 在 lea 之前找最近的 pushcclosure 调用，再取其前面的 lea rsi -> func。
        let mut func = None;
        for k in (0..win.len()).rev() {
            let w = &win[k];
            if w.ip() >= lea_ip || !(is_direct_call(w) && w.near_branch64() == pushc) {
                continue;
            }
            for b in win[..k].iter().rev() {
                if b.ip() + b.len() as u64 + 16 < w.ip() {
                    break;
                }
                if b.mnemonic() == Mnemonic::Lea
                    && b.is_ip_rel_memory_operand()
                    && b.op0_kind() == OpKind::Register
                    && b.op0_register() == Register::RSI
                {
                    func = Some(b.ip_rel_memory_address());
                    break;
                }
            }
            if func.is_some() {
                break;
            }
        }
        if let Some(f) = func
            && in_exec(elf, f)
            && ranges.entry_of(f) == Some(f)
        {
            funcs.insert(f);
            sites.push(lea_ip);
        }
        let _ = i;
    }

    if funcs.len() != 1 {
        return Err(sig_err(format!(
            "{KLEILOADLUA_CFUNC}: 静态 luaL_Reg 表未找到；pushcclosure+setfield 地标解出 {} 个候选（要求 1）。已查表：{}",
            funcs.len(),
            if checked.is_empty() {
                "（无）".to_string()
            } else {
                checked.join(", ")
            }
        )));
    }
    let Some(&func) = funcs.first() else {
        return Err(sig_err(format!("{KLEILOADLUA_CFUNC}: 未解出候选函数")));
    };
    let pattern = unique_prologue_pattern(bytes, elf, ranges, func)?;
    Ok(LocatedIoHijack {
        name: KLEILOADLUA_CFUNC.to_string(),
        rva: func,
        pattern,
        string_va: None,
        evidence: format!(
            "不在任何静态 luaL_Reg 表（已查 {}）；由 pushcclosure+setfield(GLOBALSINDEX,\"kleiloadlua\") 地标（xref 0x{:x}）解出 0x{func:x}（FDE 入口）",
            if checked.is_empty() {
                "（无）".to_string()
            } else {
                checked.join(", ")
            },
            sites[0]
        ),
        confidence: "高",
    })
}

fn symbol_rva(db: &SignatureDb, name: &str) -> Result<u64, Error> {
    let sym = db
        .symbols
        .get(name)
        .ok_or_else(|| Error::Signature(SignatureError::NotFound(name.into())))?;
    let text = sym.rva.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .ok_or_else(|| Error::Config(format!("符号 {name} 的 rva 非 0x 十六进制: {text}")))?;
    u64::from_str_radix(&hex.replace('_', ""), 16)
        .map_err(|e| Error::Config(format!("符号 {name} rva 非法: {e}")))
}

/// 定位三条 io_hijack 签名。`db` 只用于取 `lua_pushcclosure`/`lua_setfield`
/// 的 API RVA（kleiloadlua 的注册地标），不用于定位目标本身。
pub fn locate_io_hijack(exe: &Path, db: &SignatureDb) -> Result<Vec<LocatedIoHijack>, Error> {
    let bytes = std::fs::read(exe)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Elf(format!("不是有效的 ELF 文件 {}: {e}", exe.display())))?;
    let ranges = FuncRanges::parse_elf(exe)?;
    Ok(vec![
        locate_scripts_zip(&bytes, &elf, &ranges)?,
        locate_require(&bytes, &elf, &ranges)?,
        locate_kleiloadlua(&bytes, &elf, &ranges, db)?,
    ])
}

/// 运行期按 `hotfixes[name]` 的 pattern 定位函数入口（唯一命中 + FDE 入口校验）。
///
/// 与 `locate_hotfixes` 不同，这里不做引擎专属 landmark 校验，只做
/// “pattern 唯一 + 落在 .text + 是 FDE 入口”，供 `require`/`kleiloadlua`
/// 等可选钩子使用。
pub fn locate_hotfix_entry(exe: &Path, db: &SignatureDb, name: &str) -> Result<u64, Error> {
    let hf = db
        .hotfixes
        .get(name)
        .ok_or_else(|| Error::Signature(SignatureError::NotFound(name.to_string())))?;
    let bytes = std::fs::read(exe)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Elf(format!("不是有效的 ELF 文件 {}: {e}", exe.display())))?;
    let ranges = FuncRanges::parse_elf(exe)?;

    let pattern = Pattern::parse(&hf.pattern)?;
    let (text, text_va) = section_view(&bytes, &elf, ".text")?;
    let hits = pattern.find_all(text);
    if hits.len() != 1 {
        return Err(sig_err(format!(
            "{name}: hotfix pattern 命中 {} 处（要求 1）",
            hits.len()
        )));
    }
    let func = text_va + hits[0] as u64 - hf.pattern_offset;
    if ranges.entry_of(func) != Some(func) {
        return Err(sig_err(format!("{name}: 0x{func:x} 不是 FDE 函数入口")));
    }
    Ok(func)
}

/// 运行期只取 `injector.scripts_zip` 的字符串常量 RVA。
///
/// 用已入库的 hotfix pattern 定位挂载函数，再**只解码该函数体**，解出
/// `"DEV=databundles/scripts.zip\0"` 的字符串 RVA（不重扫整段 `.text`）。
pub fn locate_scripts_zip_string(exe: &Path, db: &SignatureDb) -> Result<u64, Error> {
    let func = locate_hotfix_entry(exe, db, SCRIPTS_ZIP)?;
    let bytes = std::fs::read(exe)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Elf(format!("不是有效的 ELF 文件 {}: {e}", exe.display())))?;
    let ranges = FuncRanges::parse_elf(exe)?;
    let (_, func_end) = ranges
        .range_of(func)
        .ok_or_else(|| sig_err(format!("{SCRIPTS_ZIP}: 0x{func:x} 无 FDE")))?;
    let body = decode_range(&bytes, &elf, func, func_end)?;

    let mut found: BTreeSet<u64> = BTreeSet::new();
    for ins in &body {
        if let Some(target) = lea_target(ins)
            && let Some(s) = read_cstr(&bytes, &elf, target, 64)
            && s == "DEV=databundles/scripts.zip"
        {
            found.insert(target);
        }
    }
    if found.len() != 1 {
        return Err(sig_err(format!(
            "{SCRIPTS_ZIP}: 函数体内字符串引用 {} 处（要求 1）",
            found.len()
        )));
    }
    let Some(&found) = found.first() else {
        return Err(sig_err(format!("{SCRIPTS_ZIP}: 未找到字符串引用")));
    };
    Ok(found)
}

/// 把三条 hotfix 条目合并进现有冻结格式的签名库；只替换 `"hotfixes"` 对象，
/// 其余文本逐字节保留。序列化用 `BTreeMap` 稳定顺序，重复执行逐字节相同。
pub fn merge_hotfixes_into_db(db_path: &Path, located: &[LocatedIoHijack]) -> Result<(), Error> {
    let text = std::fs::read_to_string(db_path)?;
    let mut value: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| Error::Config(format!("签名库 JSON 非法: {e}")))?;
    let root = value
        .as_object_mut()
        .ok_or_else(|| Error::Config("签名库顶层不是对象".into()))?;
    let hotfixes = root
        .entry("hotfixes")
        .or_insert_with(|| serde_json::json!({}));
    let hotfixes_obj = hotfixes
        .as_object_mut()
        .ok_or_else(|| Error::Config("hotfixes 不是对象".into()))?;
    for item in located {
        let value = serde_json::to_value(item.to_hotfix())
            .map_err(|e| Error::Config(format!("hotfix 序列化失败: {e}")))?;
        hotfixes_obj.insert(item.name.clone(), value);
    }
    let new_text = replace_hotfixes_span(&text, hotfixes)?;
    std::fs::write(db_path, new_text)?;
    Ok(())
}

fn replace_hotfixes_span(text: &str, hotfixes: &serde_json::Value) -> Result<String, Error> {
    let key = "\"hotfixes\"";
    let key_pos = text
        .find(key)
        .ok_or_else(|| Error::Config("签名库缺 \"hotfixes\" 段".into()))?;
    let colon = text[key_pos + key.len()..]
        .find(':')
        .map(|x| key_pos + key.len() + x)
        .ok_or_else(|| Error::Config("hotfixes 后缺 ':'".into()))?;
    let open = text[colon..]
        .find('{')
        .map(|x| colon + x)
        .ok_or_else(|| Error::Config("hotfixes 不是对象".into()))?;

    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    let mut close = None;
    for (i, ch) in text[open..].char_indices() {
        let idx = open + i;
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close.ok_or_else(|| Error::Config("hotfixes 对象未闭合".into()))?;

    let pretty = serde_json::to_string_pretty(hotfixes)
        .map_err(|e| Error::Config(format!("hotfixes 序列化失败: {e}")))?;
    let indented = pretty
        .lines()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line.to_string()
            } else {
                format!("  {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // `indented` 已含对象自身的 `}`；从原文本里跳过它，否则会写成 `}}`。
    Ok(format!(
        "{}{}{}",
        &text[..open],
        indented,
        &text[close + 1..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_all_counts_overlapping() {
        assert_eq!(find_all(b"aaaa", b"aa"), vec![0, 1, 2]);
    }

    #[test]
    fn replace_keeps_outer_text() {
        let text = "{\n  \"a\": 1,\n  \"hotfixes\": {\n    \"x\": {\n      \"rva\": \"0x1\"\n    }\n  },\n  \"b\": 2\n}\n";
        let hf = serde_json::json!({"y": {"rva": "0x2", "pattern": "aa", "pattern_offset": 0, "how": "landmark"}});
        let got = replace_hotfixes_span(text, &hf).unwrap();
        assert!(got.starts_with("{\n  \"a\": 1,\n  \"hotfixes\": {\n"));
        assert!(got.contains("\"y\""));
        assert!(!got.contains("}}"));
        serde_json::from_str::<serde_json::Value>(&got).expect("valid json");
        assert!(got.ends_with("  \"b\": 2\n}\n"));
    }

    #[test]
    fn golden_scripts_zip_string_points_at_the_constant() {
        let exe = Path::new(
            "/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64",
        );
        let db_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/signatures_server.json");
        if !exe.exists() || !db_path.exists() {
            eprintln!("skip: golden exe or frozen DB missing");
            return;
        }
        let db = SignatureDb::load_frozen(&db_path).expect("load frozen db");
        let rva = locate_scripts_zip_string(exe, &db).expect("locate scripts.zip string");
        let bytes = std::fs::read(exe).expect("read exe");
        let elf = Elf::parse(&bytes).expect("elf");
        let off = vaddr_to_file_offset(&elf, rva).expect("rva mapped");
        assert_eq!(
            &bytes[off..off + 28],
            b"DEV=databundles/scripts.zip\0",
            "rva 0x{rva:x} 必须指向原始常量"
        );
    }
}
