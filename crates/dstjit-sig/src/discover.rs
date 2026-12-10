//! 机械化签名发现：FDE 函数入口 + 字符串地标 + 指令指纹 + 调用图。
//!
//! v1 只产出 `{build_id, anchor, symbols}`，所有 RVA 都从当次二进制现算，
//! 代码与 JSON 里没有写死的地址。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use goblin::elf::Elf;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use dstjit_common::Error;

use crate::fde::FuncRanges;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignatureV1 {
    pub build_id: String,
    pub anchor: String,
    pub symbols: BTreeMap<String, SymbolSig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SymbolSig {
    pub offset: i64,
    pub rva: String,
    pub how: String,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub signature: SignatureV1,
    pub report: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Landmark,
    Pattern,
    Callgraph,
}

impl How {
    fn as_str(self) -> &'static str {
        match self {
            How::Landmark => "landmark",
            How::Pattern => "pattern",
            How::Callgraph => "callgraph",
        }
    }
}

struct Found {
    name: &'static str,
    rva: u64,
    how: How,
    hits: usize,
    confidence: &'static str,
}

#[derive(Clone, Debug)]
struct Sec {
    name: String,
    addr: u64,
    off: u64,
    size: u64,
    progbits: bool,
}

#[derive(Clone, Copy, Debug)]
struct IpRef {
    insn: u64,
    target: u64,
}

struct Ctx<'a> {
    bytes: &'a [u8],
    secs: Vec<Sec>,
    text: Sec,
    rodata: Sec,
    drr: Sec,
    ranges: FuncRanges,
    ip_refs: Vec<IpRef>,
    calls: Vec<(u64, u64)>,
    relocs: BTreeMap<u64, u64>,
}

impl<'a> Ctx<'a> {
    fn sec_at(&self, vaddr: u64) -> Option<&Sec> {
        self.secs
            .iter()
            .find(|s| s.progbits && s.addr <= vaddr && vaddr < s.addr + s.size)
    }
    fn file_off(&self, vaddr: u64) -> Option<u64> {
        let s = self.sec_at(vaddr)?;
        Some(s.off + (vaddr - s.addr))
    }
    fn bytes_at(&self, vaddr: u64, len: usize) -> Option<&'a [u8]> {
        let off = self.file_off(vaddr)? as usize;
        self.bytes.get(off..off + len)
    }
    fn cstr_at(&self, vaddr: u64) -> Option<String> {
        let off = self.file_off(vaddr)? as usize;
        let rest = self.bytes.get(off..)?;
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        Some(
            String::from_utf8_lossy(&rest[..end])
                .chars()
                .take(200)
                .collect(),
        )
    }
    fn fn_range(&self, entry: u64) -> Option<(u64, u64)> {
        self.ranges.range_of(entry)
    }
    fn decode_fn(&self, entry: u64) -> Vec<InsnRow> {
        match self.fn_range(entry) {
            Some((s, e)) => decode_range(self, s, e),
            None => Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct InsnRow {
    insn: Instruction,
}

fn decode_range(ctx: &Ctx, start: u64, end: u64) -> Vec<InsnRow> {
    let mut out = Vec::new();
    let Some(sec) = ctx.sec_at(start) else {
        return out;
    };
    let limit = (sec.addr + sec.size).min(end);
    let Some(bytes) = ctx.bytes_at(start, (limit - start) as usize) else {
        return out;
    };
    let mut dec = Decoder::with_ip(64, bytes, start, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    while dec.can_decode() {
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            continue;
        }
        out.push(InsnRow { insn });
    }
    out
}

fn decode_text(ctx: &Ctx) -> (Vec<IpRef>, Vec<(u64, u64)>) {
    let mut refs = Vec::new();
    let mut calls = Vec::new();
    let start = ctx.text.addr;
    let size = ctx.text.size as usize;
    let Some(bytes) = ctx.bytes_at(start, size) else {
        return (refs, calls);
    };
    let mut dec = Decoder::with_ip(64, bytes, start, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    while dec.can_decode() {
        let ip = dec.ip();
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            continue;
        }
        if insn.is_ip_rel_memory_operand()
            && matches!(insn.mnemonic(), Mnemonic::Lea | Mnemonic::Mov)
        {
            refs.push(IpRef {
                insn: ip,
                target: insn.ip_rel_memory_address(),
            });
        }
        if insn.mnemonic() == Mnemonic::Call
            && insn.op_count() > 0
            && insn.op_kind(0) == OpKind::NearBranch64
        {
            calls.push((ip, insn.near_branch64()));
        }
    }
    (refs, calls)
}

fn build_ctx<'a>(path: &Path, bytes: &'a [u8], elf: &Elf<'a>) -> Result<Ctx<'a>, Error> {
    let mut secs = Vec::new();
    for sh in &elf.section_headers {
        let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("").to_string();
        secs.push(Sec {
            name,
            addr: sh.sh_addr,
            off: sh.sh_offset,
            size: sh.sh_size,
            progbits: sh.sh_type != goblin::elf::section_header::SHT_NOBITS && sh.sh_size > 0,
        });
    }
    let find = |name: &str| -> Result<Sec, Error> {
        secs.iter()
            .find(|s| s.name == name && s.progbits)
            .cloned()
            .ok_or_else(|| Error::Other(format!("缺少 section {name}: {}", path.display())))
    };
    let text = find(".text")?;
    let rodata = find(".rodata")?;
    let drr = find(".data.rel.ro").or_else(|_| {
        // 有的构建没有 .data.rel.ro；退化为空 section，地标只搜 .rodata。
        Ok::<Sec, Error>(Sec {
            name: ".data.rel.ro".into(),
            addr: 0,
            off: 0,
            size: 0,
            progbits: false,
        })
    })?;
    let ranges = FuncRanges::parse_elf(path)?;

    let mut relocs: BTreeMap<u64, u64> = BTreeMap::new();
    for r in elf.dynrelas.iter() {
        if r.r_type == 8
            && let Some(a) = r.r_addend
            && a >= 0
        {
            relocs.insert(r.r_offset, a as u64);
        }
    }
    for r in elf.dynrels.iter() {
        if r.r_type == 8
            && let Some(off) = secs
                .iter()
                .find(|s| s.progbits && s.addr <= r.r_offset && r.r_offset < s.addr + s.size)
                .map(|s| s.off + r.r_offset - s.addr)
            && let Some(b) = bytes.get(off as usize..off as usize + 8)
        {
            relocs.insert(r.r_offset, u64::from_le_bytes(b.try_into().unwrap()));
        }
    }

    let mut ctx = Ctx {
        bytes,
        secs,
        text,
        rodata,
        drr,
        ranges,
        ip_refs: Vec::new(),
        calls: Vec::new(),
        relocs,
    };
    let (refs, calls) = decode_text(&ctx);
    ctx.ip_refs = refs;
    ctx.calls = calls;
    Ok(ctx)
}

fn mem_rdi(insn: &Instruction) -> Option<(u64, bool)> {
    for idx in 0..insn.op_count() {
        if insn.op_kind(idx) == OpKind::Memory
            && insn.memory_base() == Register::RDI
            && insn.memory_index() == Register::None
        {
            return Some((insn.memory_displacement64(), idx == 0));
        }
    }
    None
}

fn is_ret(insn: &Instruction) -> bool {
    insn.mnemonic() == Mnemonic::Ret
}

fn nop_like(insn: &Instruction) -> bool {
    matches!(
        insn.mnemonic(),
        Mnemonic::Nop | Mnemonic::Endbr64 | Mnemonic::Int3
    )
}

// ---------------------------------------------------------------------------
// 地标串
// ---------------------------------------------------------------------------

struct LandmarkSpec {
    needle: &'static str,
    symbol: Option<&'static str>,
}

const LANDMARKS: &[LandmarkSpec] = &[
    LandmarkSpec {
        needle: "Lua 5.1",
        symbol: Some("luaopen_base"),
    },
    LandmarkSpec {
        needle: "invalid key to 'next'",
        symbol: Some("luaH_next"),
    },
    LandmarkSpec {
        needle: "bad argument #%d",
        symbol: Some("luaL_argerror"),
    },
    LandmarkSpec {
        needle: "attempt to %s",
        symbol: Some("luaG_typeerror"),
    },
    LandmarkSpec {
        needle: "stack overflow",
        symbol: None,
    },
    LandmarkSpec {
        needle: "collectgarbage",
        symbol: None,
    },
    LandmarkSpec {
        needle: "table expected",
        symbol: None,
    },
    LandmarkSpec {
        needle: "cfunction expected",
        symbol: None,
    },
];

fn find_occurrences(ctx: &Ctx, needle: &str) -> Vec<u64> {
    let nb = needle.as_bytes();
    let mut hits = Vec::new();
    for s in [&ctx.rodata, &ctx.drr] {
        if !s.progbits || s.size == 0 {
            continue;
        }
        let Some(end) = s.off.checked_add(s.size).map(|v| v as usize) else {
            continue;
        };
        let Some(data) = ctx.bytes.get(s.off as usize..end) else {
            continue;
        };
        if data.len() < nb.len() {
            continue;
        }
        for i in 0..=data.len() - nb.len() {
            if &data[i..i + nb.len()] == nb {
                hits.push(s.addr + i as u64);
            }
        }
    }
    hits.sort_unstable();
    hits.dedup();
    hits
}

fn exact_or_prefix(ctx: &Ctx, needle: &str) -> (Vec<u64>, Vec<u64>) {
    let mut exact = Vec::new();
    let mut prefix = Vec::new();
    for addr in find_occurrences(ctx, needle) {
        let Some(s) = ctx.cstr_at(addr) else { continue };
        if s == needle {
            exact.push(addr);
        } else if s.starts_with(needle) {
            prefix.push(addr);
        }
    }
    (exact, prefix)
}

/// 返回 (函数入口 -> 指令 xref 数)。
fn entries_for_targets(ctx: &Ctx, targets: &[u64]) -> BTreeMap<u64, usize> {
    let target_set: HashSet<u64> = targets.iter().copied().collect();
    let mut out: BTreeMap<u64, usize> = BTreeMap::new();
    for r in &ctx.ip_refs {
        if target_set.contains(&r.target)
            && let Some(entry) = ctx.ranges.entry_of(r.insn)
        {
            *out.entry(entry).or_default() += 1;
        }
    }
    out
}

fn resolve_landmarks(ctx: &Ctx) -> Result<(BTreeMap<&'static str, Found>, String), Error> {
    let mut named: BTreeMap<&'static str, Found> = BTreeMap::new();
    let mut evidence = String::new();
    for spec in LANDMARKS {
        let (exact, prefix) = exact_or_prefix(ctx, spec.needle);
        let mut entries = entries_for_targets(ctx, &exact);
        let mut mode = "exact";
        if entries.is_empty() {
            entries = entries_for_targets(ctx, &prefix);
            mode = if exact.is_empty() {
                "prefix"
            } else {
                "exact-empty->prefix"
            };
        }
        let _ = writeln!(
            evidence,
            "{}\tmode={mode}\texact_occurrences={}\tprefix_occurrences={}\tfunctions={}\txrefs={}",
            spec.needle,
            exact.len(),
            prefix.len(),
            entries.len(),
            entries.values().sum::<usize>()
        );
        if let Some(symbol) = spec.symbol {
            match entries.len() {
                0 => {
                    return Err(Error::Signature(format!(
                        "{symbol}: unresolved（地标 {:?} 无 xref 命中，exact={} prefix={}）",
                        spec.needle,
                        exact.len(),
                        prefix.len()
                    )));
                }
                1 => {
                    let (&entry, _xrefs) = entries.iter().next().unwrap();
                    named.insert(
                        symbol,
                        Found {
                            name: symbol,
                            rva: entry,
                            how: How::Landmark,
                            hits: 1,
                            confidence: "high",
                        },
                    );
                }
                n => {
                    let list: Vec<String> = entries.keys().map(|a| format!("{a:#x}")).collect();
                    return Err(Error::Signature(format!(
                        "{symbol}: ambiguous（地标 {:?} 落到 {n} 个函数: {}）",
                        spec.needle,
                        list.join(", ")
                    )));
                }
            }
        }
    }
    Ok((named, evidence))
}

// ---------------------------------------------------------------------------
// lualibs 表 -> luaL_openlibs / lua_newstate
// ---------------------------------------------------------------------------

fn find_lualibs_table(ctx: &Ctx) -> Result<(u64, Vec<(String, u64)>), Error> {
    let drr = &ctx.drr;
    if !drr.progbits || drr.size == 0 {
        return Err(Error::Signature("luaL_openlibs: 缺少 .data.rel.ro".into()));
    }
    let known: HashSet<&str> = [
        "",
        "package",
        "table",
        "io",
        "os",
        "string",
        "math",
        "debug",
        "bit",
        "jit",
        "ffi",
        "coroutine",
    ]
    .into_iter()
    .collect();
    let mut candidates: Vec<(u64, Vec<(String, u64)>)> = Vec::new();
    for (&addr, &name_ptr) in &ctx.relocs {
        if addr < drr.addr || addr + 16 > drr.addr + drr.size {
            continue;
        }
        let Some(name0) = ctx.cstr_at(name_ptr) else {
            continue;
        };
        if !name0.is_empty() {
            continue;
        }
        let mut names = Vec::new();
        for k in 0..64u64 {
            let nslot = addr + 16 * k;
            let fslot = nslot + 8;
            let (Some(&np), Some(&fp)) = (ctx.relocs.get(&nslot), ctx.relocs.get(&fslot)) else {
                break;
            };
            let Some(ns) = ctx.cstr_at(np) else { break };
            if k > 0 && !known.contains(ns.as_str()) {
                break;
            }
            if fp < ctx.text.addr || fp >= ctx.text.addr + ctx.text.size {
                break;
            }
            names.push((ns, fp));
        }
        if names.len() >= 5 {
            candidates.push((addr, names));
        }
    }
    candidates.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    match candidates.first() {
        Some((addr, names)) => Ok((*addr, names.clone())),
        None => Err(Error::Signature(
            "luaL_openlibs: 未找到 lualibs 指针表".into(),
        )),
    }
}

fn find_openlibs(ctx: &Ctx, table: u64, table_len: usize) -> Result<(u64, usize), Error> {
    let lo = table;
    let hi = table + 16 * table_len as u64;
    let mut entries = BTreeSet::new();
    let mut hits = 0usize;
    for r in &ctx.ip_refs {
        if r.target >= lo
            && r.target < hi
            && let Some(e) = ctx.ranges.entry_of(r.insn)
        {
            entries.insert(e);
            hits += 1;
        }
    }
    match entries.len() {
        1 => Ok((*entries.iter().next().unwrap(), hits)),
        n => Err(Error::Signature(format!(
            "luaL_openlibs: 期望唯一函数，实际 {n} 个（table {table:#x}, refs={hits}）"
        ))),
    }
}

fn fn_targets(ctx: &Ctx, caller: u64) -> HashSet<u64> {
    let (s, e) = ctx.fn_range(caller).unwrap_or((0, 0));
    let mut out = HashSet::new();
    for &(ip, target) in &ctx.calls {
        if ip >= s
            && ip < e
            && let Some((ts, _)) = ctx.ranges.range_of(target)
            && ts == target
        {
            out.insert(target);
        }
    }
    out
}

fn indirect_call_through_rdi(ctx: &Ctx, entry: u64) -> bool {
    let insns = ctx.decode_fn(entry);
    let mut copies: HashSet<Register> = HashSet::new();
    copies.insert(Register::RDI);
    let mut saw_size_imm = false;
    for row in insns.iter().take(32) {
        let insn = &row.insn;
        match insn.mnemonic() {
            Mnemonic::Mov if insn.op_count() == 2 => {
                if insn.op_kind(0) == OpKind::Register && insn.op_kind(1) == OpKind::Register {
                    let dst = insn.op_register(0);
                    let src = insn.op_register(1);
                    if copies.contains(&src) {
                        copies.insert(dst);
                    } else {
                        copies.remove(&dst);
                    }
                } else if insn.op_kind(0) == OpKind::Register {
                    copies.remove(&insn.op_register(0));
                }
                if insn.op_count() == 2
                    && insn.op_kind(0) == OpKind::Register
                    && insn.op_register(0) == Register::ECX
                    && matches!(
                        insn.op_kind(1),
                        OpKind::Immediate8 | OpKind::Immediate16 | OpKind::Immediate32
                    )
                {
                    saw_size_imm = true;
                }
            }
            Mnemonic::Call
                if insn.op_count() == 1
                    && insn.op_kind(0) == OpKind::Register
                    && copies.contains(&insn.op_register(0)) =>
            {
                return saw_size_imm;
            }
            _ => {}
        }
    }
    false
}

fn has_allocator_callsite(ctx: &Ctx, caller: u64, callee: u64) -> bool {
    let insns = ctx.decode_fn(caller);
    let rows: Vec<&InsnRow> = insns.iter().collect();
    for (i, row) in rows.iter().enumerate() {
        let insn = &row.insn;
        if insn.mnemonic() == Mnemonic::Call
            && insn.op_count() == 1
            && insn.op_kind(0) == OpKind::NearBranch64
            && insn.near_branch64() == callee
        {
            let lo = i.saturating_sub(10);
            for prev in &rows[lo..i] {
                let p = &prev.insn;
                if p.mnemonic() == Mnemonic::Lea
                    && p.op_count() == 2
                    && p.op_kind(0) == OpKind::Register
                    && p.op_register(0) == Register::RDI
                    && p.is_ip_rel_memory_operand()
                {
                    return true;
                }
            }
        }
    }
    false
}

fn find_newstate(ctx: &Ctx, openlibs: u64) -> Result<u64, Error> {
    let callers: BTreeSet<u64> = ctx
        .calls
        .iter()
        .filter(|&&(_, t)| t == openlibs)
        .filter_map(|&(from, _)| ctx.ranges.entry_of(from))
        .collect();
    if callers.is_empty() {
        return Err(Error::Signature(
            "lua_newstate: 找不到 luaL_openlibs 的调用者".into(),
        ));
    }
    let mut common: Option<HashSet<u64>> = None;
    for &caller in &callers {
        let targets = fn_targets(ctx, caller);
        common = Some(match common {
            None => targets,
            Some(prev) => prev.intersection(&targets).copied().collect(),
        });
    }
    let mut candidates = Vec::new();
    for target in common.unwrap_or_default() {
        if target == openlibs {
            continue;
        }
        if ctx.ranges.range_of(target).map(|r| r.0) != Some(target) {
            continue;
        }
        if !indirect_call_through_rdi(ctx, target) {
            continue;
        }
        if !callers
            .iter()
            .any(|&c| has_allocator_callsite(ctx, c, target))
        {
            continue;
        }
        candidates.push(target);
    }
    candidates.sort_unstable();
    candidates.dedup();
    match candidates.len() {
        1 => Ok(candidates[0]),
        n => Err(Error::Signature(format!(
            "lua_newstate: 期望唯一候选，实际 {n} 个: {}",
            candidates
                .iter()
                .map(|a| format!("{a:#x}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

// ---------------------------------------------------------------------------
// 指纹：lua_settop / lua_pcall
// ---------------------------------------------------------------------------

fn find_gettop_like(ctx: &Ctx) -> Vec<(u64, u64, u64)> {
    let mut out = Vec::new();
    for &(start, end) in ctx.ranges.ranges() {
        if end - start > 0x30 || start < ctx.text.addr || start >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(start);
        for i in 0..insns.len().saturating_sub(3) {
            let a = &insns[i].insn;
            let b = &insns[i + 1].insn;
            let c = &insns[i + 2].insn;
            let d = &insns[i + 3].insn;
            if a.mnemonic() != Mnemonic::Mov
                || a.op_count() != 2
                || a.op_kind(0) != OpKind::Register
                || a.op_kind(1) != OpKind::Memory
            {
                continue;
            }
            let reg = a.op_register(0);
            let Some((top_off, false)) = mem_rdi(a) else {
                continue;
            };
            if b.mnemonic() != Mnemonic::Sub
                || b.op_count() != 2
                || b.op_kind(0) != OpKind::Register
                || b.op_register(0) != reg
            {
                continue;
            }
            let Some((base_off, false)) = mem_rdi(b) else {
                continue;
            };
            if base_off != top_off + 8 {
                continue;
            }
            let is_shift4 = (c.mnemonic() == Mnemonic::Sar || c.mnemonic() == Mnemonic::Shr)
                && c.op_count() == 2
                && c.op_kind(0) == OpKind::Register
                && c.op_register(0) == reg
                && c.op_kind(1) == OpKind::Immediate8
                && c.immediate8() == 4;
            if !is_shift4 {
                continue;
            }
            if !(is_ret(d) || (nop_like(d) && insns.get(i + 4).is_some_and(|r| is_ret(&r.insn)))) {
                continue;
            }
            out.push((start, top_off, base_off));
            break;
        }
    }
    out
}

fn settop_fingerprint(insns: &[InsnRow], top_off: u64, base_off: u64, size: u64) -> bool {
    if !(0x10..=0x200).contains(&size) {
        return false;
    }
    let mut test_idx = None;
    let mut writes_top = false;
    let mut reads_base = false;
    let mut adds_one = false;
    let mut neg_branch_near_test = false;
    let mut ends_ret = false;
    for (i, row) in insns.iter().enumerate() {
        let insn = &row.insn;
        match insn.mnemonic() {
            Mnemonic::Test if insn.op_count() >= 1 && insn.op_register(0) == Register::ESI => {
                test_idx = Some(i);
            }
            Mnemonic::Cmp
                if insn.op_count() == 2
                    && insn.op_register(0) == Register::ESI
                    && insn.op_kind(1) == OpKind::Immediate8
                    && insn.immediate8() == 0 =>
            {
                test_idx = Some(i);
            }
            _ => {}
        }
        if let Some((disp, dest)) = mem_rdi(insn) {
            if disp == top_off && dest {
                writes_top = true;
            }
            if disp == base_off && !dest {
                reads_base = true;
            }
        }
        match insn.mnemonic() {
            Mnemonic::Add if insn.op_count() == 2 && imm_is(insn, 1) => {
                adds_one = true;
            }
            Mnemonic::Inc => adds_one = true,
            Mnemonic::Lea
                if insn.op_count() == 2
                    && insn.op_kind(1) == OpKind::Memory
                    && insn.memory_base() == Register::RSI
                    && insn.memory_displacement64() == 1 =>
            {
                adds_one = true;
            }
            _ => {}
        }
        if insn.mnemonic() != Mnemonic::Ret {
            ends_ret = false;
        }
        if is_ret(insn) {
            ends_ret = true;
        }
    }
    if let Some(t) = test_idx {
        for row in insns.iter().skip(t + 1).take(3) {
            let m = row.insn.mnemonic();
            if matches!(
                m,
                Mnemonic::Js
                    | Mnemonic::Jns
                    | Mnemonic::Jl
                    | Mnemonic::Jle
                    | Mnemonic::Jge
                    | Mnemonic::Jg
                    | Mnemonic::Jb
            ) {
                neg_branch_near_test = true;
            }
        }
    }
    test_idx.is_some() && writes_top && reads_base && adds_one && neg_branch_near_test && ends_ret
}

fn imm_is(insn: &Instruction, v: i64) -> bool {
    match insn.op_count() {
        2 => match insn.op_kind(1) {
            OpKind::Immediate8 => insn.immediate8() as i64 == v,
            OpKind::Immediate8to16 => insn.immediate8to16() as i64 == v,
            OpKind::Immediate8to32 => insn.immediate8to32() as i64 == v,
            OpKind::Immediate8to64 => insn.immediate8to64() == v,
            OpKind::Immediate32 => insn.immediate32() as i32 as i64 == v,
            OpKind::Immediate32to64 => insn.immediate32to64() == v,
            _ => false,
        },
        _ => false,
    }
}

fn find_settop(ctx: &Ctx) -> Result<(u64, u64, u64, u64), Error> {
    let gettops = find_gettop_like(ctx);
    if gettops.is_empty() {
        return Err(Error::Signature(
            "lua_settop: unresolved（未找到 lua_gettop 指纹）".into(),
        ));
    }
    let gettop_list: Vec<String> = gettops
        .iter()
        .map(|(a, t, b)| format!("{a:#x}(top+{t:#x},base+{b:#x})"))
        .collect();
    let mut tried = Vec::new();
    let mut candidates = Vec::new();
    for &(gettop, top_off, base_off) in &gettops {
        let Some((_, gend)) = ctx.fn_range(gettop) else {
            continue;
        };
        let Some(&(next_start, next_end)) = ctx.ranges.ranges().iter().find(|r| r.0 > gend) else {
            continue;
        };
        tried.push(format!("{next_start:#x}"));
        let insns = ctx.decode_fn(next_start);
        if settop_fingerprint(&insns, top_off, base_off, next_end - next_start) {
            candidates.push((next_start, gettop, top_off, base_off));
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    match candidates.len() {
        1 => Ok(candidates[0]),
        0 => Err(Error::Signature(format!(
            "lua_settop: unresolved（lua_gettop 后继函数不含 settop 指纹：test esi / 负分支 / top-base 调整；gettop={} tried={}）",
            gettop_list.join(", "),
            tried.join(", ")
        ))),
        n => Err(Error::Signature(format!(
            "lua_settop: ambiguous（{n} 个候选: {}）",
            candidates
                .iter()
                .map(|c| format!("{:#x}", c.0))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn helper_tail_calls(ctx: &Ctx, entry: u64) -> bool {
    let (s, e) = match ctx.fn_range(entry) {
        Some(r) => r,
        None => return false,
    };
    if e - s > 0x40 {
        return false;
    }
    let insns = ctx.decode_fn(entry);
    for row in insns {
        let insn = &row.insn;
        match insn.mnemonic() {
            Mnemonic::Jmp if insn.op_count() == 1 && insn.op_kind(0) == OpKind::NearBranch64 => {
                let t = insn.near_branch64();
                if ctx.ranges.range_of(t).map(|r| r.0) == Some(t) {
                    return true;
                }
            }
            Mnemonic::Call if insn.op_count() == 1 && insn.op_kind(0) == OpKind::NearBranch64 => {
                let t = insn.near_branch64();
                if ctx.ranges.range_of(t).map(|r| r.0) == Some(t) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn find_pcall(ctx: &Ctx) -> Result<u64, Error> {
    let mut candidates = Vec::new();
    for &(start, end) in ctx.ranges.ranges() {
        let size = end - start;
        if !(0x40..=0x400).contains(&size) {
            continue;
        }
        if start < ctx.text.addr || start >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(start);
        let mut has_ecx_probe = false;
        let mut has_multert = false;
        let mut has_ci_adjust = false;
        let mut helper_lea = false;
        let mut protected_call = false;
        for row in &insns {
            let insn = &row.insn;
            match insn.mnemonic() {
                Mnemonic::Test if insn.op_count() >= 1 && insn.op_register(0) == Register::ECX => {
                    has_ecx_probe = true;
                }
                Mnemonic::Cmp
                    if insn.op_count() == 2
                        && insn.op_register(0) == Register::ECX
                        && insn.op_kind(1) == OpKind::Immediate8
                        && insn.immediate8() == 0 =>
                {
                    has_ecx_probe = true;
                }
                Mnemonic::Cmp if insn.op_count() == 2 => {
                    let imm_minus1 = match insn.op_kind(1) {
                        OpKind::Immediate8 => insn.immediate8() as i8 as i64 == -1,
                        OpKind::Immediate8to32 => insn.immediate8to32() as i64 == -1,
                        OpKind::Immediate32 => insn.immediate32() as i32 as i64 == -1,
                        _ => false,
                    };
                    if imm_minus1 {
                        has_multert = true;
                    }
                    if insn.op_kind(1) == OpKind::Memory && insn.memory_displacement64() == 0x10 {
                        has_ci_adjust = true;
                    }
                    if insn.op_kind(0) == OpKind::Memory && insn.memory_displacement64() == 0x10 {
                        has_ci_adjust = true;
                    }
                }
                Mnemonic::Call
                    if insn.op_count() == 1 && insn.op_kind(0) == OpKind::NearBranch64 =>
                {
                    let t = insn.near_branch64();
                    if let Some((ts, te)) = ctx.ranges.range_of(t) {
                        let sz = te - ts;
                        if ts == t && (0x60..=0x500).contains(&sz) {
                            protected_call = true;
                        }
                    }
                }
                _ => {}
            }
        }
        for r in &ctx.ip_refs {
            if r.insn < start || r.insn >= end {
                continue;
            }
            let target = r.target;
            if let Some((ts, te)) = ctx.ranges.range_of(target)
                && ts == target
                && te - ts <= 0x40
                && helper_tail_calls(ctx, target)
            {
                helper_lea = true;
            }
        }
        if has_ecx_probe && has_multert && has_ci_adjust && helper_lea && protected_call {
            candidates.push(start);
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    match candidates.len() {
        1 => Ok(candidates[0]),
        n => Err(Error::Signature(format!(
            "lua_pcall: 期望唯一候选，实际 {n} 个: {}",
            candidates
                .iter()
                .map(|a| format!("{a:#x}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

// ---------------------------------------------------------------------------
// luaopen_base 交叉验证 / build id
// ---------------------------------------------------------------------------

fn verify_openbase(
    ctx: &Ctx,
    openbase: u64,
    table: u64,
    table_names: &[(String, u64)],
) -> Result<usize, Error> {
    if table_names.first().map(|(_, f)| *f) != Some(openbase) {
        return Err(Error::Signature(format!(
            "luaopen_base: lualibs 首项函数 {:#x} != Lua 5.1 地标函数 {openbase:#x}",
            table_names.first().map(|(_, f)| *f).unwrap_or(0)
        )));
    }
    let _ = table;
    let (s, e) = ctx
        .fn_range(openbase)
        .ok_or_else(|| Error::Signature("luaopen_base: 不在 FDE 范围内".into()))?;
    let (exact, prefix) = exact_or_prefix(ctx, "collectgarbage");
    let occs = if exact.is_empty() { prefix } else { exact };
    if occs.is_empty() {
        return Err(Error::Signature(
            "luaopen_base: collectgarbage 字符串缺失".into(),
        ));
    }
    let mut slots = Vec::new();
    for (&slot, &target) in &ctx.relocs {
        if occs.contains(&target) {
            slots.push(slot);
        }
    }
    if slots.is_empty() {
        return Err(Error::Signature(
            "luaopen_base: collectgarbage 没有 .data.rel.ro 指针引用".into(),
        ));
    }
    let mut hits = 0usize;
    for r in &ctx.ip_refs {
        if r.insn < s || r.insn >= e {
            continue;
        }
        for &slot in &slots {
            if r.target <= slot && slot < r.target + 0x400 {
                hits += 1;
            }
        }
    }
    if hits == 0 {
        return Err(Error::Signature(
            "luaopen_base: 函数体内没有引用 collectgarbage 所在表".into(),
        ));
    }
    Ok(hits)
}

fn hex16(data: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in data {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn build_id(bytes: &[u8], elf: &Elf) -> String {
    let file = Sha256::digest(bytes);
    let mut layout = Sha256::new();
    for sh in &elf.section_headers {
        let name = elf.shdr_strtab.get_at(sh.sh_name).unwrap_or("");
        layout.update(name.as_bytes());
        layout.update([0u8]);
        layout.update(sh.sh_addr.to_le_bytes());
        layout.update(sh.sh_offset.to_le_bytes());
        layout.update(sh.sh_size.to_le_bytes());
    }
    let file_hex = hex16(&file);
    let layout_hex = hex16(&layout.finalize());
    format!("{}+{}", &file_hex[..16], &layout_hex[..16])
}

// ---------------------------------------------------------------------------
// 对外入口
// ---------------------------------------------------------------------------

pub fn sign(path: &Path) -> Result<Analysis, Error> {
    let bytes = std::fs::read(path)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
    let ctx = build_ctx(path, &bytes, &elf)?;
    let bid = build_id(&bytes, &elf);

    let (mut found, landmark_evidence) = resolve_landmarks(&ctx)?;
    let (table, table_names) = find_lualibs_table(&ctx)?;
    let (openlibs, openlibs_hits) = find_openlibs(&ctx, table, table_names.len())?;
    let newstate = find_newstate(&ctx, openlibs)?;
    let (settop, gettop, top_off, base_off) = find_settop(&ctx)?;
    let pcall = find_pcall(&ctx)?;

    let openbase = found
        .get("luaopen_base")
        .ok_or_else(|| Error::Signature("luaopen_base: 地标未解析".into()))?
        .rva;
    let openbase_refs = verify_openbase(&ctx, openbase, table, &table_names)?;

    found.insert(
        "lua_settop",
        Found {
            name: "lua_settop",
            rva: settop,
            how: How::Pattern,
            hits: 1,
            confidence: "high",
        },
    );
    found.insert(
        "lua_pcall",
        Found {
            name: "lua_pcall",
            rva: pcall,
            how: How::Pattern,
            hits: 1,
            confidence: "high",
        },
    );
    found.insert(
        "lua_newstate",
        Found {
            name: "lua_newstate",
            rva: newstate,
            how: How::Callgraph,
            hits: 1,
            confidence: "high",
        },
    );

    let anchor = "lua_newstate";
    let anchor_rva = found
        .get(anchor)
        .ok_or_else(|| Error::Signature("anchor lua_newstate 缺失".into()))?
        .rva;

    let mut symbols = BTreeMap::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "# dstjit sign-report\n# build_id={bid}\n# anchor={anchor} rva={anchor_rva:#x}\n# fde: count={} cie={} hdr={:?}\n# text: {:#x}..{:#x}\n# gettop={gettop:#x} top_off={top_off:#x} base_off={base_off:#x}\n# lualibs_table={table:#x} entries={} luaL_openlibs={openlibs:#x} refs={openlibs_hits} luaopen_base_collectgarbage_refs={openbase_refs}",
        ctx.ranges.fde_count(),
        ctx.ranges.cie_count(),
        ctx.ranges.hdr_count(),
        ctx.text.addr,
        ctx.text.addr + ctx.text.size,
        table_names.len(),
    );
    let _ = writeln!(report, "# landmark evidence:\n{landmark_evidence}");
    let _ = writeln!(
        report,
        "# name\thow\trva\toffset\tfde_entry\thits\tconfidence"
    );
    for f in found.values() {
        let rva = f.rva;
        let offset = rva as i64 - anchor_rva as i64;
        let fde_entry = ctx.ranges.entry_of(rva).unwrap_or(rva);
        let hits = f.hits;
        let _ = writeln!(
            report,
            "{}\t{}\t0x{:x}\t{}\t0x{:x}\t{}\t{}",
            f.name,
            f.how.as_str(),
            rva,
            offset,
            fde_entry,
            hits,
            f.confidence
        );
        symbols.insert(
            f.name.to_string(),
            SymbolSig {
                offset,
                rva: format!("0x{rva:x}"),
                how: f.how.as_str().to_string(),
            },
        );
    }

    Ok(Analysis {
        signature: SignatureV1 {
            build_id: bid,
            anchor: anchor.to_string(),
            symbols,
        },
        report,
    })
}

pub fn verify(path: &Path, expected: &SignatureV1) -> Result<Analysis, Error> {
    let got = sign(path)?;
    if got.signature.build_id != expected.build_id {
        return Err(Error::Signature(format!(
            "verify: build_id 不一致（binary={}, json={}）",
            got.signature.build_id, expected.build_id
        )));
    }
    if got.signature.anchor != expected.anchor {
        return Err(Error::Signature(format!(
            "verify: anchor 不一致（binary={}, json={}）",
            got.signature.anchor, expected.anchor
        )));
    }
    if got.signature.symbols != expected.symbols {
        let mut msgs = Vec::new();
        for (name, exp) in &expected.symbols {
            match got.signature.symbols.get(name) {
                None => msgs.push(format!("{name}: binary 未产出")),
                Some(got_sym) if got_sym != exp => msgs.push(format!(
                    "{name}: 不一致（binary rva={} offset={} how={}, json rva={} offset={} how={}）",
                    got_sym.rva, got_sym.offset, got_sym.how, exp.rva, exp.offset, exp.how
                )),
                Some(_) => {}
            }
        }
        for name in got.signature.symbols.keys() {
            if !expected.symbols.contains_key(name) {
                msgs.push(format!("{name}: json 缺失"));
            }
        }
        return Err(Error::Signature(format!(
            "verify: symbols 不一致: {}",
            msgs.join("; ")
        )));
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str =
        "/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64";

    #[test]
    fn missing_and_non_elf_are_errors() {
        assert!(sign(Path::new("/no/such/dstjit-binary")).is_err());
        let path = std::env::temp_dir().join(format!("dstjit-sign-not-elf-{}", std::process::id()));
        std::fs::write(&path, b"not an elf").unwrap();
        assert!(sign(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn golden_fixture_sign_verify_idempotent_and_mutation() {
        let fixture = Path::new(FIXTURE);
        if !fixture.exists() {
            eprintln!("skip: fixture 不存在 {FIXTURE}");
            return;
        }
        let a = sign(fixture).expect("golden sign 必须成功");
        for name in [
            "lua_settop",
            "lua_pcall",
            "lua_newstate",
            "luaH_next",
            "luaL_argerror",
            "luaG_typeerror",
            "luaopen_base",
        ] {
            assert!(a.signature.symbols.contains_key(name), "缺少 {name}");
        }
        let json_a = serde_json::to_string_pretty(&a.signature).unwrap();
        let b = sign(fixture).unwrap();
        let json_b = serde_json::to_string_pretty(&b.signature).unwrap();
        assert_eq!(json_a, json_b, "sign 必须幂等");
        verify(fixture, &a.signature).expect("verify 必须成功");
        let mut bad = a.signature.clone();
        bad.symbols.get_mut("lua_settop").unwrap().rva = "0x1".into();
        assert!(
            verify(fixture, &bad).is_err(),
            "JSON 不一致时 verify 必须失败"
        );

        // 动态定位 lua_settop 内的 `test esi,esi` (85 f6) 并翻转 1 字节。
        let settop_rva = u64::from_str_radix(
            a.signature.symbols["lua_settop"]
                .rva
                .trim_start_matches("0x"),
            16,
        )
        .unwrap();
        let ranges = FuncRanges::parse_elf(fixture).unwrap();
        let (_, end) = ranges.range_of(settop_rva).unwrap();
        let mut bytes = std::fs::read(fixture).unwrap();
        let start = settop_rva as usize;
        let end = end as usize;
        let pos = (start..end.saturating_sub(1))
            .find(|&i| bytes[i] == 0x85 && bytes[i + 1] == 0xf6)
            .expect("lua_settop 指纹 test esi,esi");
        bytes[pos] = 0x84;
        let mutated = std::env::temp_dir().join(format!("dstjit-mut-{}.bin", std::process::id()));
        std::fs::write(&mutated, &bytes).unwrap();
        let err = sign(&mutated);
        let _ = std::fs::remove_file(&mutated);
        let msg = format!("{}", err.expect_err("翻转指纹后 sign 必须失败"));
        assert!(
            msg.contains("lua_settop"),
            "失败信息应指出 lua_settop: {msg}"
        );
    }

    #[test]
    fn truncated_elf_is_error() {
        let fixture = Path::new(FIXTURE);
        if !fixture.exists() {
            eprintln!("skip: fixture 不存在 {FIXTURE}");
            return;
        }
        let bytes = std::fs::read(fixture).unwrap();
        let mut cut = bytes[..bytes.len().min(128)].to_vec();
        if cut.len() >= 8 {
            // 保留 ELF magic/class，但截断 section header 表。
            cut[4] = 2;
        }
        let path = std::env::temp_dir().join(format!("dstjit-trunc-{}.bin", std::process::id()));
        std::fs::write(&path, &cut).unwrap();
        let err = sign(&path);
        let _ = std::fs::remove_file(&path);
        assert!(err.is_err());
    }
}
