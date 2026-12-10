//! 机械化签名发现：FDE 函数入口 + 字符串地标 + 指令指纹 + 调用图 + 唯一 pattern。
//!
//! v2 产出双锚 + 每条 symbol 的唯一字节 pattern；所有 RVA 都从当次二进制现算，
//! 代码与 JSON 里没有写死的地址。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use goblin::elf::Elf;
use iced_x86::{ConstantOffsets, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use dstjit_common::Error;

use crate::fde::FuncRanges;

/// 模板定义版本：地标表/指纹/pattern 生成规则变化时 +1。
pub const DEFINITION_REVISION: u32 = 1;
/// JSON 结构版本。
pub const FORMAT_VERSION: u32 = 2;
pub const PLATFORM: &str = "linux-x64";
pub const ROLE: &str = "server";

pub const EXISTING_V2_SYMBOLS: &[&str] = &[
    "lua_settop",
    "lua_pcall",
    "lua_newstate",
    "luaH_next",
    "luaL_argerror",
    "luaG_typeerror",
    "luaopen_base",
    "lua_gettop",
    "lua_type",
    "lua_pushstring",
    "lua_tostring",
    "lua_gettable",
    "lua_settable",
    "lua_newindex",
    "lua_pushvalue",
    "lua_createtable",
    "lua_next",
    "lua_gc",
    "lua_close",
    "lua_newthread",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignatureV2 {
    pub definition_revision: u32,
    pub format_version: u32,
    pub platform: String,
    pub role: String,
    pub build_id: String,
    pub anchor: AnchorSig,
    pub backup_anchor: AnchorSig,
    /// `backup_anchor.rva - anchor.rva`（字节，带符号）。
    pub anchor_distance: i64,
    pub symbols: BTreeMap<String, SymbolSig>,
    /// 引擎冻结元数据（由四级引擎产出时存在；旧 JSON 可缺省）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EngineMeta {
    pub reference_json_sha256: String,
    pub reference_so_sha256: String,
    /// "default" | "size-equal"
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnchorSig {
    pub name: String,
    pub rva: String,
    /// `(值, 是否通配)`；起点为函数入口，pattern_offset 恒为 0。
    pub pattern: Vec<(u8, bool)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SymbolSig {
    pub offset: i64,
    pub rva: String,
    pub how: String,
    pub pattern: Vec<(u8, bool)>,
    /// 窗口起点相对函数入口。
    pub pattern_offset: usize,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub signature: SignatureV2,
    pub report: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    Landmark,
    Pattern,
    Callgraph,
}

impl How {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            How::Landmark => "landmark",
            How::Pattern => "pattern",
            How::Callgraph => "callgraph",
        }
    }
}

pub(crate) struct Found {
    name: &'static str,
    rva: u64,
    how: How,
}

#[derive(Clone, Debug)]
pub(crate) struct Sec {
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

pub(crate) struct Ctx<'a> {
    bytes: &'a [u8],
    secs: Vec<Sec>,
    text: Sec,
    rodata: Sec,
    drr: Sec,
    pub(crate) ranges: FuncRanges,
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
    pub(crate) fn bytes_at(&self, vaddr: u64, len: usize) -> Option<&'a [u8]> {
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
    pub(crate) fn fn_range(&self, entry: u64) -> Option<(u64, u64)> {
        self.ranges.range_of(entry)
    }
    pub(crate) fn decode_fn(&self, entry: u64) -> Vec<InsnRow> {
        match self.fn_range(entry) {
            Some((s, e)) => decode_range(self, s, e),
            None => Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InsnRow {
    pub(crate) insn: Instruction,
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

pub(crate) fn build_ctx<'a>(path: &Path, bytes: &'a [u8], elf: &Elf<'a>) -> Result<Ctx<'a>, Error> {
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

pub(crate) fn imm_is(insn: &Instruction, v: i64) -> bool {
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
// 额外 13 条 API 的结构识别
// ---------------------------------------------------------------------------

pub(crate) fn is_entry(ctx: &Ctx, addr: u64) -> bool {
    ctx.ranges.range_of(addr).map(|r| r.0) == Some(addr)
}

fn entry_before(ctx: &Ctx, addr: u64) -> Option<u64> {
    let i = ctx.ranges.ranges().partition_point(|r| r.0 < addr);
    (i > 0).then(|| ctx.ranges.ranges()[i - 1].0)
}

pub(crate) fn direct_calls(ctx: &Ctx, entry: u64) -> Vec<(u64, u64)> {
    let Some((s, e)) = ctx.fn_range(entry) else {
        return Vec::new();
    };
    ctx.calls
        .iter()
        .filter(|&&(ip, _)| ip >= s && ip < e)
        .copied()
        .collect()
}

fn unique_candidates(name: &str, mut cands: Vec<u64>) -> Result<u64, Error> {
    cands.sort_unstable();
    cands.dedup();
    match cands.len() {
        1 => Ok(cands[0]),
        0 => Err(Error::Signature(format!("{name}: unresolved（无候选）"))),
        n => Err(Error::Signature(format!(
            "{name}: ambiguous（{n} 个候选: {}）",
            cands
                .iter()
                .map(|a| format!("{a:#x}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn find_index2adr(ctx: &Ctx) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x50..=0x140).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size
        {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let mut test_esi = false;
        let mut pseudo = 0usize;
        let mut has_base = false;
        let mut shl4 = false;
        for row in &insns {
            let insn = &row.insn;
            match insn.mnemonic() {
                Mnemonic::Test if insn.op_count() >= 1 && insn.op_register(0) == Register::ESI => {
                    test_esi = true;
                }
                Mnemonic::Cmp if insn.op_count() == 2 => {
                    if insn.op_kind(1) == OpKind::Immediate32 {
                        let v = insn.immediate32();
                        if (0xffff_d8e0..=0xffff_d900).contains(&v) {
                            pseudo += 1;
                        }
                    }
                }
                Mnemonic::Shl
                    if insn.op_count() == 2
                        && insn.op_kind(1) == OpKind::Immediate8
                        && insn.immediate8() == 4 =>
                {
                    shl4 = true;
                }
                _ => {}
            }
            if let Some((disp, false)) = mem_rdi(insn)
                && disp == 0x18
            {
                has_base = true;
            }
        }
        if test_esi && pseudo >= 3 && has_base && shl4 {
            cands.push(s);
        }
    }
    unique_candidates("index2adr", cands)
}

fn find_type(ctx: &Ctx, index2adr: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x10..=0x80).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let calls: Vec<u64> = direct_calls(ctx, s)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|&t| is_entry(ctx, t))
            .collect();
        if calls.iter().filter(|&&t| t == index2adr).count() != 1 {
            continue;
        }
        let mut minus1 = false;
        let mut type_load = false;
        let mut niltv_lea = false;
        for row in &insns {
            let insn = &row.insn;
            match insn.mnemonic() {
                Mnemonic::Mov if insn.op_count() == 2 => {
                    if insn.op_kind(1) == OpKind::Immediate32 && insn.immediate32() == 0xffff_ffff {
                        minus1 = true;
                    }
                    if insn.op_kind(1) == OpKind::Memory
                        && insn.memory_displacement64() == 8
                        && insn.memory_base() == Register::RAX
                    {
                        type_load = true;
                    }
                }
                Mnemonic::Lea if insn.is_ip_rel_memory_operand() => niltv_lea = true,
                _ => {}
            }
        }
        if minus1 && type_load && niltv_lea {
            cands.push(s);
        }
    }
    unique_candidates("lua_type", cands)
}

fn find_pushvalue(ctx: &Ctx, index2adr: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if sz > 0x50 || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let calls = direct_calls(ctx, s);
        if calls.len() != 1 || calls.iter().filter(|&&(_, t)| t == index2adr).count() != 1 {
            continue;
        }
        let mut l_copies: HashSet<Register> = HashSet::new();
        l_copies.insert(Register::RDI);
        let mut top_push = false;
        let mut mem_writes = 0usize;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Mov
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Register
                && insn.op_kind(1) == OpKind::Register
            {
                let dst = insn.op_register(0);
                let src = insn.op_register(1);
                if l_copies.contains(&src) {
                    l_copies.insert(dst);
                } else {
                    l_copies.remove(&dst);
                }
            }
            if insn.mnemonic() == Mnemonic::Add
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && l_copies.contains(&insn.memory_base())
                && insn.memory_displacement64() == 0x10
                && imm_is(insn, 0x10)
            {
                top_push = true;
            }
            if insn.op_count() > 0 && insn.op_kind(0) == OpKind::Memory {
                mem_writes += 1;
            }
        }
        if top_push && mem_writes >= 2 {
            cands.push(s);
        }
    }
    unique_candidates("lua_pushvalue", cands)
}

fn find_tolstring(ctx: &Ctx) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x30..=0x120).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size
        {
            continue;
        }
        let insns = ctx.decode_fn(s);
        if !insns.iter().any(|r| {
            r.insn.mnemonic() == Mnemonic::Call && r.insn.op_kind(0) == OpKind::NearBranch64
        }) {
            continue;
        }
        let mut type4 = false;
        let mut rdx_copies: HashSet<Register> = HashSet::new();
        rdx_copies.insert(Register::RDX);
        let mut len_store = false;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Mov
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Register
                && insn.op_kind(1) == OpKind::Register
            {
                let dst = insn.op_register(0);
                let src = insn.op_register(1);
                if rdx_copies.contains(&src) {
                    rdx_copies.insert(dst);
                } else {
                    rdx_copies.remove(&dst);
                }
            }
            if insn.mnemonic() == Mnemonic::Cmp
                && insn.op_count() == 2
                && imm_is(insn, 4)
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_displacement64() == 8
            {
                type4 = true;
            }
            if insn.op_count() > 0
                && insn.op_kind(0) == OpKind::Memory
                && rdx_copies.contains(&insn.memory_base())
            {
                len_store = true;
            }
        }
        if type4 && len_store {
            cands.push(s);
        }
    }
    unique_candidates("lua_tolstring", cands)
}

fn find_gettable(ctx: &Ctx, index2adr: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x20..=0x80).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        if direct_calls(ctx, s)
            .iter()
            .filter(|&&(_, t)| t == index2adr)
            .count()
            != 1
        {
            continue;
        }
        let mut tail_jmp = false;
        let mut neg16 = false;
        let mut top_change = false;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Jmp
                && insn.op_count() == 1
                && insn.op_kind(0) == OpKind::NearBranch64
                && is_entry(ctx, insn.near_branch64())
            {
                tail_jmp = true;
            }
            if insn.mnemonic() == Mnemonic::Lea
                && insn.op_count() == 2
                && insn.op_kind(1) == OpKind::Memory
                && insn.memory_displacement64() == u64::MAX - 15
            {
                neg16 = true;
            }
            if (insn.mnemonic() == Mnemonic::Add || insn.mnemonic() == Mnemonic::Sub)
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_displacement64() == 0x10
            {
                top_change = true;
            }
        }
        if tail_jmp && neg16 && !top_change {
            cands.push(s);
        }
    }
    unique_candidates("lua_gettable", cands)
}

fn find_settable(ctx: &Ctx, index2adr: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x20..=0x100).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size
        {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let idx_calls = direct_calls(ctx, s)
            .iter()
            .filter(|&&(_, t)| t == index2adr)
            .count();
        if idx_calls != 1 {
            continue;
        }
        let mut l_copies: HashSet<Register> = HashSet::new();
        l_copies.insert(Register::RDI);
        let mut sub20 = false;
        let mut writes_after: HashSet<Register> = HashSet::new();
        let mut call_seen = 0usize;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Mov
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Register
                && insn.op_kind(1) == OpKind::Register
            {
                let dst = insn.op_register(0);
                let src = insn.op_register(1);
                if l_copies.contains(&src) {
                    l_copies.insert(dst);
                } else {
                    l_copies.remove(&dst);
                }
            }
            if insn.mnemonic() == Mnemonic::Call {
                call_seen += 1;
            }
            if insn.mnemonic() == Mnemonic::Sub
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && l_copies.contains(&insn.memory_base())
                && insn.memory_displacement64() == 0x10
                && imm_is(insn, 0x20)
            {
                sub20 = true;
            }
            if call_seen >= 2
                && insn.op_count() > 0
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_base() == Register::RAX
            {
                writes_after.insert(Register::RAX);
            }
        }
        if sub20 && writes_after.is_empty() {
            cands.push(s);
        }
    }
    unique_candidates("lua_settable", cands)
}

fn find_createtable(ctx: &Ctx, index2adr: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x30..=0x100).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size
        {
            continue;
        }
        let insns = ctx.decode_fn(s);
        if direct_calls(ctx, s).iter().any(|&(_, t)| t == index2adr) {
            continue;
        }
        let calls: Vec<u64> = direct_calls(ctx, s)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|&t| is_entry(ctx, t))
            .collect();
        if calls.is_empty() {
            continue;
        }
        let mut type5 = false;
        let mut top_push = false;
        let mut saw_call = false;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Call && insn.op_kind(0) == OpKind::NearBranch64 {
                saw_call = true;
            }
            if saw_call
                && insn.mnemonic() == Mnemonic::Mov
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_displacement64() == 8
                && insn.op_kind(1) == OpKind::Immediate32
                && insn.immediate32() == 5
            {
                type5 = true;
            }
            if insn.mnemonic() == Mnemonic::Add
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_displacement64() == 0x10
                && imm_is(insn, 0x10)
            {
                top_push = true;
            }
        }
        if type5 && top_push {
            cands.push(s);
        }
    }
    unique_candidates("lua_createtable", cands)
}

fn find_next(ctx: &Ctx, lua_h_next: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        if e - s > 0x100 {
            continue;
        }
        if direct_calls(ctx, s).iter().any(|&(_, t)| t == lua_h_next) {
            cands.push(s);
        }
    }
    unique_candidates("lua_next", cands)
}

fn find_gc(ctx: &Ctx) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if sz < 0x80 || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let mut cmp8 = false;
        let mut gc_fields = false;
        let mut indirect_jmp = false;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Cmp
                && insn.op_count() == 2
                && insn.op_register(0) == Register::ESI
                && imm_is(insn, 8)
            {
                cmp8 = true;
            }
            if insn.mnemonic() == Mnemonic::Mov
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && (insn.memory_displacement64() == 0x90 || insn.memory_displacement64() == 0x94)
            {
                gc_fields = true;
            }
            if insn.mnemonic() == Mnemonic::Jmp
                && insn.op_count() == 1
                && insn.op_kind(0) == OpKind::Register
            {
                indirect_jmp = true;
            }
        }
        if cmp8 && gc_fields && indirect_jmp {
            cands.push(s);
        }
    }
    unique_candidates("lua_gc", cands)
}

fn find_close(ctx: &Ctx) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        if e - s < 0x60 || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let mut global = None;
        let mut mainthread = false;
        let mut lea_entry = false;
        if insns.first().map(|r| r.insn.mnemonic()) != Some(Mnemonic::Endbr64) {
            continue;
        }
        for (idx, row) in insns.iter().enumerate() {
            let insn = &row.insn;
            if idx < 8
                && insn.mnemonic() == Mnemonic::Lea
                && insn.is_ip_rel_memory_operand()
                && (ctx.text.addr..ctx.text.addr + ctx.text.size)
                    .contains(&insn.ip_rel_memory_address())
            {
                lea_entry = true;
            }
            if insn.mnemonic() == Mnemonic::Mov && insn.op_count() == 2 {
                if insn.op_kind(0) == OpKind::Register
                    && insn.op_kind(1) == OpKind::Memory
                    && insn.memory_base() == Register::RDI
                    && insn.memory_displacement64() == 0x20
                {
                    global = Some(insn.op_register(0));
                } else if let Some(g) = global
                    && insn.op_kind(1) == OpKind::Memory
                    && insn.memory_base() == g
                    && insn.memory_displacement64() == 0xb0
                {
                    mainthread = true;
                }
            }
        }
        if mainthread && lea_entry {
            cands.push(s);
        }
    }
    unique_candidates("lua_close", cands)
}

fn find_newthread(ctx: &Ctx) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for &(s, e) in ctx.ranges.ranges() {
        let sz = e - s;
        if !(0x30..=0xa0).contains(&sz) || s < ctx.text.addr || s >= ctx.text.addr + ctx.text.size {
            continue;
        }
        let insns = ctx.decode_fn(s);
        let calls: Vec<u64> = direct_calls(ctx, s)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|&t| is_entry(ctx, t))
            .collect();
        if calls.is_empty() {
            continue;
        }
        let mut call_seen = false;
        let mut store_ret = false;
        let mut type8 = false;
        let mut top_push = false;
        for row in &insns {
            let insn = &row.insn;
            if insn.mnemonic() == Mnemonic::Call && insn.op_kind(0) == OpKind::NearBranch64 {
                call_seen = true;
                continue;
            }
            if call_seen && insn.mnemonic() == Mnemonic::Mov && insn.op_count() == 2 {
                if insn.op_kind(0) == OpKind::Memory
                    && insn.op_kind(1) == OpKind::Register
                    && insn.op_register(1) == Register::RAX
                {
                    store_ret = true;
                }
                if insn.op_kind(0) == OpKind::Memory
                    && insn.memory_displacement64() == 8
                    && insn.op_kind(1) == OpKind::Immediate32
                    && insn.immediate32() == 8
                {
                    type8 = true;
                }
            }
            if insn.mnemonic() == Mnemonic::Add
                && insn.op_count() == 2
                && insn.op_kind(0) == OpKind::Memory
                && insn.memory_displacement64() == 0x10
                && imm_is(insn, 0x10)
            {
                top_push = true;
            }
        }
        if store_ret && type8 && top_push {
            cands.push(s);
        }
    }
    unique_candidates("lua_newthread", cands)
}

fn find_lua_call(ctx: &Ctx, pcall: u64) -> Result<u64, Error> {
    let prev = entry_before(ctx, pcall)
        .ok_or_else(|| Error::Signature("lua_call: lua_pcall 之前没有函数".into()))?;
    let insns = ctx.decode_fn(prev);
    let menv = insns.iter().any(|r| {
        r.insn.mnemonic() == Mnemonic::Cmp && r.insn.op_count() == 2 && imm_is(&r.insn, -1)
    });
    let calls = direct_calls(ctx, prev);
    if menv && calls.iter().any(|&(_, t)| is_entry(ctx, t)) {
        Ok(prev)
    } else {
        Err(Error::Signature(format!(
            "lua_call: lua_pcall 前驱 {prev:#x} 指纹不匹配"
        )))
    }
}

fn find_pushstring(ctx: &Ctx, openlibs: u64, lua_call: u64) -> Result<u64, Error> {
    let mut cands = Vec::new();
    for (_, target) in direct_calls(ctx, openlibs) {
        if target == lua_call || !is_entry(ctx, target) {
            continue;
        }
        let has_plt_call = direct_calls(ctx, target)
            .iter()
            .any(|&(_, t)| t < ctx.text.addr || t >= ctx.text.addr + ctx.text.size);
        let has_tail = ctx.decode_fn(target).iter().any(|r| {
            r.insn.mnemonic() == Mnemonic::Jmp
                && r.insn.op_count() == 1
                && r.insn.op_kind(0) == OpKind::NearBranch64
                && is_entry(ctx, r.insn.near_branch64())
        });
        if has_plt_call && has_tail {
            cands.push(target);
        }
    }
    unique_candidates("lua_pushstring", cands)
}

// ---------------------------------------------------------------------------
// 供 clues 引擎复用的只读查询
// ---------------------------------------------------------------------------

pub(crate) fn clue_landmark_entry_set(ctx: &Ctx, needle: &str) -> BTreeSet<u64> {
    let (exact, prefix) = exact_or_prefix(ctx, needle);
    let mut entries = entries_for_targets(ctx, &exact);
    if entries.is_empty() {
        entries = entries_for_targets(ctx, &prefix);
    }
    entries.keys().copied().collect()
}

pub(crate) fn clue_callers_of(ctx: &Ctx, target: u64) -> BTreeSet<u64> {
    let mut out: BTreeSet<u64> = ctx
        .calls
        .iter()
        .filter(|&&(_, t)| t == target)
        .filter_map(|&(ip, _)| ctx.ranges.entry_of(ip))
        .collect();
    // tail jmp 也视为调用边（Lua 5.1 的薄包装常用 jmp 尾跳）。
    for &(s, _) in ctx.ranges.ranges() {
        let insns = ctx.decode_fn(s);
        if insns.iter().any(|row| {
            row.insn.mnemonic() == Mnemonic::Jmp
                && row.insn.op_count() == 1
                && row.insn.op_kind(0) == OpKind::NearBranch64
                && row.insn.near_branch64() == target
        }) {
            out.insert(s);
        }
    }
    out
}

pub(crate) fn clue_callees_of(ctx: &Ctx, caller: u64) -> BTreeSet<u64> {
    let Some((s, e)) = ctx.fn_range(caller) else {
        return BTreeSet::new();
    };
    ctx.calls
        .iter()
        .filter(|&&(ip, _)| ip >= s && ip < e)
        .filter_map(|&(_, t)| {
            let (ts, _) = ctx.ranges.range_of(t)?;
            (ts == t).then_some(t)
        })
        .collect()
}

pub(crate) fn clue_all_entries(ctx: &Ctx) -> BTreeSet<u64> {
    ctx.ranges
        .ranges()
        .iter()
        .filter(|r| r.0 >= ctx.text.addr && r.0 < ctx.text.addr + ctx.text.size)
        .map(|r| r.0)
        .collect()
}

pub(crate) fn clue_imm_values(ctx: &Ctx, entry: u64) -> BTreeSet<i64> {
    let mut out = BTreeSet::new();
    for row in ctx.decode_fn(entry) {
        let insn = &row.insn;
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
            out.insert(v);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 唯一 pattern 生成
// ---------------------------------------------------------------------------

const PATTERN_BUDGETS: [usize; 11] = [16, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512];

fn module_span(ctx: &Ctx) -> (u64, u64) {
    let mut lo = u64::MAX;
    let mut hi = 0u64;
    for s in &ctx.secs {
        if s.size == 0 {
            continue;
        }
        lo = lo.min(s.addr);
        hi = hi.max(s.addr + s.size);
    }
    (lo, hi)
}

fn field_value(code: &[u8], off: usize, size: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..size {
        v |= (code[off + i] as u64) << (8 * i);
    }
    v
}

fn wildcard_range(bytes: &mut [(u8, bool)], off: usize, size: usize) {
    for b in bytes.iter_mut().skip(off).take(size) {
        b.1 = true;
    }
}

fn mask_instruction(
    ctx: &Ctx,
    code: &[u8],
    insn: &Instruction,
    offs: &ConstantOffsets,
    next_ip: u64,
) -> Vec<(u8, bool)> {
    let mut out: Vec<(u8, bool)> = code[..insn.len()].iter().map(|&b| (b, false)).collect();
    let (mod_lo, mod_hi) = module_span(ctx);
    let text_lo = ctx.text.addr;
    let text_hi = ctx.text.addr + ctx.text.size;

    let disp_off = offs.displacement_offset();
    let disp_size = offs.displacement_size();
    if disp_size > 0 {
        let wildcard = if insn.is_ip_rel_memory_operand() {
            true
        } else if disp_size == 4 || disp_size == 8 {
            let v = field_value(code, disp_off, disp_size);
            (text_lo..text_hi).contains(&v)
        } else {
            false
        };
        if wildcard {
            wildcard_range(&mut out, disp_off, disp_size);
        }
    }

    let is_mov = matches!(insn.mnemonic(), Mnemonic::Mov);
    let module_imm = is_mov
        && (0..insn.op_count()).any(|i| {
            let v = match insn.op_kind(i) {
                OpKind::Immediate8to16 => insn.immediate8to16() as u64,
                OpKind::Immediate8to32 => insn.immediate8to32() as u64,
                OpKind::Immediate8to64 => insn.immediate8to64() as u64,
                OpKind::Immediate32to64 => insn.immediate32to64() as u64,
                OpKind::Immediate32 => insn.immediate32() as u64,
                OpKind::Immediate64 => insn.immediate64(),
                _ => return false,
            };
            (mod_lo..mod_hi).contains(&v)
        });
    for (off, size) in [
        (offs.immediate_offset(), offs.immediate_size()),
        (offs.immediate_offset2(), offs.immediate_size2()),
    ] {
        if size == 0 {
            continue;
        }
        let is_near_branch = (0..insn.op_count()).any(|i| {
            insn.op_kind(i) == OpKind::NearBranch64 && insn.op_register(i) == Register::None
        });
        let raw_in_text = (size == 4 || size == 8) && {
            let v = field_value(code, off, size);
            (text_lo..text_hi).contains(&v)
        };
        let _ = next_ip;
        if is_near_branch || module_imm || raw_in_text {
            wildcard_range(&mut out, off, size);
        }
    }
    out
}

pub(crate) fn count_pattern_matches(ctx: &Ctx, pattern: &[(u8, bool)]) -> (usize, Option<u64>) {
    if pattern.is_empty() {
        return (0, None);
    }
    let Some(text) = ctx.bytes_at(ctx.text.addr, ctx.text.size as usize) else {
        return (0, None);
    };
    let plen = pattern.len();
    if plen > text.len() {
        return (0, None);
    }
    let anchors: Vec<(usize, u8)> = pattern
        .iter()
        .enumerate()
        .filter(|(_, (_, w))| !*w)
        .take(4)
        .map(|(i, (v, _))| (i, *v))
        .collect();
    let mut count = 0usize;
    let mut first = None;
    if let Some(&(first_idx, first_byte)) = anchors.first() {
        let mut start = 0usize;
        while start + plen <= text.len() {
            let Some(pos) = memchr::memchr(first_byte, &text[start..]) else {
                break;
            };
            let p = start + pos;
            if p + plen > text.len() {
                break;
            }
            if anchors
                .iter()
                .all(|&(i, v)| p + i < text.len() && text[p + i] == v)
                && pattern
                    .iter()
                    .enumerate()
                    .all(|(i, (v, w))| *w || text[p + i] == *v)
            {
                count += 1;
                if first.is_none() {
                    first = Some(ctx.text.addr + p as u64);
                }
                if count >= 2 {
                    break;
                }
            }
            start = p + 1;
        }
        let _ = first_idx;
    } else {
        for p in 0..=text.len() - plen {
            if pattern
                .iter()
                .enumerate()
                .all(|(i, (v, w))| *w || text[p + i] == *v)
            {
                count += 1;
                if first.is_none() {
                    first = Some(ctx.text.addr + p as u64);
                }
                if count >= 2 {
                    break;
                }
            }
        }
    }
    (count, first)
}

pub(crate) fn generate_pattern(ctx: &Ctx, entry: u64) -> Result<Vec<(u8, bool)>, Error> {
    let (s, e) = ctx
        .fn_range(entry)
        .ok_or_else(|| Error::Signature(format!("pattern: {entry:#x} 不在 FDE 内")))?;
    let size = (e - s) as usize;
    if size == 0 {
        return Err(Error::Signature(format!("pattern: {entry:#x} 函数为空")));
    }
    let code = ctx
        .bytes_at(entry, size)
        .ok_or_else(|| Error::Signature(format!("pattern: {entry:#x} 字节越界")))?;
    let mut dec = Decoder::with_ip(64, code, entry, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    let mut pieces: Vec<(usize, Vec<(u8, bool)>)> = Vec::new();
    let mut total = 0usize;
    while dec.can_decode() && total < 512 {
        let ip = dec.ip();
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            break;
        }
        let off = (ip - entry) as usize;
        let offs = dec.get_constant_offsets(&insn);
        let masked = mask_instruction(ctx, &code[off..], &insn, &offs, ip + insn.len() as u64);
        total += masked.len();
        pieces.push((off, masked));
    }
    let mut last_len = usize::MAX;
    let mut last_count = 0usize;
    for &budget in &PATTERN_BUDGETS {
        let mut pattern = Vec::new();
        for (_, piece) in &pieces {
            if pattern.len() + piece.len() > budget {
                break;
            }
            pattern.extend_from_slice(piece);
        }
        if pattern.is_empty() {
            continue;
        }
        if pattern.len() == last_len {
            if pattern.len() == size {
                break;
            }
            continue;
        }
        last_len = pattern.len();
        let (count, first) = count_pattern_matches(ctx, &pattern);
        last_count = count;
        if count == 1 && first.and_then(|a| ctx.ranges.entry_of(a)) == Some(entry) {
            return Ok(pattern);
        }
    }
    Err(Error::Signature(format!(
        "pattern: {entry:#x} 在 512B 预算内不唯一（matches={last_count}, last_len={last_len}）"
    )))
}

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

pub(crate) fn build_id(bytes: &[u8], elf: &Elf) -> String {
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

    let index2adr = find_index2adr(&ctx)?;
    let lua_call = find_lua_call(&ctx, pcall)?;
    let pushstring = find_pushstring(&ctx, openlibs, lua_call)?;
    let lua_type = find_type(&ctx, index2adr)?;
    let pushvalue = find_pushvalue(&ctx, index2adr)?;
    let tolstring = find_tolstring(&ctx)?;
    let gettable = find_gettable(&ctx, index2adr)?;
    let settable = find_settable(&ctx, index2adr)?;
    let createtable = find_createtable(&ctx, index2adr)?;
    let lua_h_next = found
        .get("luaH_next")
        .ok_or_else(|| Error::Signature("luaH_next: 地标未解析".into()))?
        .rva;
    let lua_next = find_next(&ctx, lua_h_next)?;
    let gc = find_gc(&ctx)?;
    let close = find_close(&ctx)?;
    let newthread = find_newthread(&ctx)?;

    let mut add = |name: &'static str, rva: u64, how: How| {
        found.insert(name, Found { name, rva, how });
    };
    add("lua_settop", settop, How::Pattern);
    add("lua_pcall", pcall, How::Pattern);
    add("lua_newstate", newstate, How::Callgraph);
    add("lua_gettop", gettop, How::Pattern);
    add("lua_type", lua_type, How::Pattern);
    add("lua_pushstring", pushstring, How::Callgraph);
    add("lua_tostring", tolstring, How::Pattern);
    add("lua_gettable", gettable, How::Pattern);
    add("lua_settable", settable, How::Pattern);
    add("lua_newindex", settable, How::Pattern);
    add("lua_pushvalue", pushvalue, How::Pattern);
    add("lua_createtable", createtable, How::Pattern);
    add("lua_next", lua_next, How::Callgraph);
    add("lua_gc", gc, How::Pattern);
    add("lua_close", close, How::Pattern);
    add("lua_newthread", newthread, How::Pattern);

    let mut syms: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for f in found.values() {
        syms.insert(f.name.to_string(), (f.rva, f.how.as_str().to_string()));
    }
    let extra = format!(
        "# gettop={gettop:#x} top_off={top_off:#x} base_off={base_off:#x}\n# lualibs_table={table:#x} entries={} luaL_openlibs={openlibs:#x} refs={openlibs_hits} luaopen_base_collectgarbage_refs={openbase_refs}\n# index2adr={index2adr:#x} lua_call={lua_call:#x}\n# aliases: lua_tostring=lua_tolstring({tolstring:#x}), lua_newindex=lua_settable({settable:#x})\n# landmark evidence:\n{landmark_evidence}",
        table_names.len()
    );
    let mut patterns = BTreeMap::new();
    finish_sign(&ctx, bid, syms, &mut patterns, extra)
}

/// 线索驱动入口：rva/how 来自 `clues::resolve_full`，pattern 复用同一生成器。
pub fn sign_with_clues(path: &Path, clues: &crate::clues::CluesFile) -> Result<Analysis, Error> {
    let bytes = std::fs::read(path)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
    let ctx = build_ctx(path, &bytes, &elf)?;
    let bid = build_id(&bytes, &elf);
    let run = crate::clues::run(clues, &ctx.ranges, &ctx)?;
    let mut syms: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for r in &run.resolved {
        syms.insert(r.name.clone(), (r.rva, r.how.clone()));
    }
    let missing: Vec<&str> = EXISTING_V2_SYMBOLS
        .iter()
        .copied()
        .filter(|n| !syms.contains_key(*n))
        .collect();
    if !missing.is_empty() {
        return Err(Error::Signature(format!(
            "clues: 原有 v2 符号未 resolved: {}",
            missing.join(", ")
        )));
    }

    let tier_of = |name: &str| -> String {
        clues
            .entries
            .iter()
            .find(|e| e.name == name)
            .and_then(|e| e.tier.clone())
            .unwrap_or_else(|| "existing".to_string())
    };
    let is_target = |name: &str| matches!(tier_of(name).as_str(), "A" | "B" | "C1");
    let target_total = clues
        .entries
        .iter()
        .filter(|e| matches!(e.tier.as_deref(), Some("A" | "B" | "C1")))
        .count();
    let resolved_analyst = run.resolved.iter().filter(|r| is_target(&r.name)).count();
    let failed_analyst = run
        .failures
        .iter()
        .filter(|f| matches!(f.tier.as_str(), "A" | "B" | "C1"))
        .count();
    let skipped_c2 = run.skipped.iter().filter(|s| s.tier == "C2").count();
    let skipped_m = run.skipped.iter().filter(|s| s.tier == "M").count();
    let overridden_c2 = clues
        .entries
        .iter()
        .filter(|e| {
            e.tier.as_deref() == Some("C2") && e.hint.as_deref() != Some("needs_reference_impl")
        })
        .count();
    let overridden_m = clues
        .entries
        .iter()
        .filter(|e| {
            e.tier.as_deref() == Some("M") && e.hint.as_deref() != Some("needs_reference_impl")
        })
        .count();
    let active_total = clues
        .entries
        .iter()
        .filter(|e| e.hint.as_deref() != Some("needs_reference_impl"))
        .count();

    let mut rows: Vec<(String, String, String, String, String, String)> = Vec::new();
    for r in &run.resolved {
        rows.push((
            r.name.clone(),
            tier_of(&r.name),
            format!("0x{:x}", r.rva),
            r.how.clone(),
            r.matches.to_string(),
            "-".to_string(),
        ));
    }
    for f in &run.failures {
        rows.push((
            f.name.clone(),
            f.tier.clone(),
            "-".to_string(),
            "-".to_string(),
            "0".to_string(),
            f.reason.clone(),
        ));
    }
    for s in &run.skipped {
        rows.push((
            s.name.clone(),
            s.tier.clone(),
            "-".to_string(),
            "-".to_string(),
            "-".to_string(),
            "needs_reference_impl".to_string(),
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut coverage = format!(
        "# resolved={resolved_analyst}/{target_total} failed={failed_analyst} skipped_C2={skipped_c2} skipped_M={skipped_m}\n# existing20={}/20 overridden_C2={overridden_c2} overridden_M={overridden_m} active_total={active_total} failures_total={}\n# name | tier | rva | how | hits | reason\n",
        EXISTING_V2_SYMBOLS
            .iter()
            .filter(|n| syms.contains_key(**n))
            .count(),
        run.failures.len(),
    );
    for (name, tier, rva, how, hits, reason) in rows {
        let _ = writeln!(
            coverage,
            "{name} | {tier} | {rva} | {how} | {hits} | {reason}"
        );
    }
    let extra = format!(
        "# clues: entries={} resolved={}\n{coverage}# aliases: {}",
        clues.entries.len(),
        run.resolved.len(),
        syms.keys()
            .filter(|n| n.as_str() == "lua_tostring" || n.as_str() == "lua_newindex")
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut patterns = run.patterns;
    finish_sign(&ctx, bid, syms, &mut patterns, extra)
}

pub(crate) fn finish_sign(
    ctx: &Ctx<'_>,
    bid: String,
    syms: BTreeMap<String, (u64, String)>,
    patterns: &mut BTreeMap<u64, Vec<(u8, bool)>>,
    extra: String,
) -> Result<Analysis, Error> {
    let anchor_name = "lua_newstate";
    let backup_name = "lua_pcall";
    let anchor_rva = syms
        .get(anchor_name)
        .ok_or_else(|| Error::Signature("anchor lua_newstate 缺失".into()))?
        .0;
    let backup_rva = syms
        .get(backup_name)
        .ok_or_else(|| Error::Signature("backup anchor lua_pcall 缺失".into()))?
        .0;

    let mut symbols = BTreeMap::new();
    let mut report = String::new();
    let _ = writeln!(
        report,
        "# dstjit sign-report\n# definition_revision={DEFINITION_REVISION} format_version={FORMAT_VERSION}\n# build_id={bid}\n# anchor={anchor_name} rva={anchor_rva:#x} backup={backup_name} rva={backup_rva:#x} distance={}\n# fde: count={} cie={} hdr={:?}\n# text: {:#x}..{:#x}\n{extra}",
        (backup_rva as i64 - anchor_rva as i64).abs(),
        ctx.ranges.fde_count(),
        ctx.ranges.cie_count(),
        ctx.ranges.hdr_count(),
        ctx.text.addr,
        ctx.text.addr + ctx.text.size,
    );
    let _ = writeln!(
        report,
        "# name\thow\trva\toffset\tfde_entry\thits\tconfidence\tpattern_len\tpattern_matches\tmethod"
    );
    for (name, (rva, how)) in &syms {
        let pattern = match patterns.get(rva) {
            Some(p) => p.clone(),
            None => {
                let p = generate_pattern(ctx, *rva)
                    .map_err(|e| Error::Signature(format!("{name}: {e}")))?;
                patterns.insert(*rva, p.clone());
                p
            }
        };
        let (count, first) = count_pattern_matches(ctx, &pattern);
        if count != 1 || first.and_then(|a| ctx.ranges.entry_of(a)) != Some(*rva) {
            return Err(Error::Signature(format!(
                "{name}: pattern 复核失败（matches={count}, first={:?}, expected={rva:#x}）",
                first.map(|a| format!("{a:#x}"))
            )));
        }
        let offset = *rva as i64 - anchor_rva as i64;
        let fde_entry = ctx.ranges.entry_of(*rva).unwrap_or(*rva);
        let _ = writeln!(
            report,
            "{}\t{}\t0x{:x}\t{}\t0x{:x}\t1\thigh\t{}\t{}\t{}",
            name,
            how,
            rva,
            offset,
            fde_entry,
            pattern.len(),
            count,
            method_note(name)
        );
        symbols.insert(
            name.clone(),
            SymbolSig {
                offset,
                rva: format!("0x{rva:x}"),
                how: how.clone(),
                pattern,
                pattern_offset: 0,
            },
        );
    }

    let anchor_pattern = patterns
        .get(&anchor_rva)
        .cloned()
        .ok_or_else(|| Error::Signature("anchor pattern 缺失".into()))?;
    let backup_pattern = patterns
        .get(&backup_rva)
        .cloned()
        .ok_or_else(|| Error::Signature("backup anchor pattern 缺失".into()))?;
    let signature = SignatureV2 {
        definition_revision: DEFINITION_REVISION,
        format_version: FORMAT_VERSION,
        platform: PLATFORM.to_string(),
        role: ROLE.to_string(),
        build_id: bid,
        anchor: AnchorSig {
            name: anchor_name.to_string(),
            rva: format!("0x{anchor_rva:x}"),
            pattern: anchor_pattern,
        },
        backup_anchor: AnchorSig {
            name: backup_name.to_string(),
            rva: format!("0x{backup_rva:x}"),
            pattern: backup_pattern,
        },
        anchor_distance: (backup_rva as i64 - anchor_rva as i64).abs(),
        symbols,
        engine: None,
    };
    Ok(Analysis { signature, report })
}

fn parse_rva(text: &str) -> Result<u64, Error> {
    let t = text.trim();
    let t = t.strip_prefix("0x").unwrap_or(t);
    u64::from_str_radix(t, 16).map_err(|e| Error::Signature(format!("非法 rva {text:?}: {e}")))
}

fn method_note(name: &str) -> &'static str {
    match name {
        "lua_settop" => "adjacent lua_gettop + test esi / negative idx / top-base adjust",
        "lua_pcall" => "test ecx + lea f_call->luaD_call + call luaD_pcall + LUA_MULTRET",
        "lua_newstate" => "luaL_openlibs caller intersection + indirect alloc through rdi",
        "luaH_next" => "landmark invalid key to 'next' xref",
        "luaL_argerror" => "landmark bad argument #%d xref",
        "luaG_typeerror" => "landmark attempt to %s xref",
        "luaopen_base" => "landmark Lua 5.1 + collectgarbage table cross-check",
        "lua_gettop" => "mov [rdi+top] - [rdi+base], sar 4",
        "lua_type" => "index2adr + niltv cmp + type load / LUA_TNONE",
        "lua_pushstring" => "luaL_openlibs 2nd call target + strlen PLT + tail jmp",
        "lua_tostring" => "alias of lua_tolstring (len-out + type 4)",
        "lua_gettable" => "index2adr + tail jmp meta_tget + top-0x10",
        "lua_settable" => "index2adr + meta_tset + top -= 0x20",
        "lua_newindex" => "alias of lua_settable",
        "lua_pushvalue" => "index2adr + copy 16B to top + top += 0x10",
        "lua_createtable" => "no index2adr + tab_new call + push type 5",
        "lua_next" => "callgraph -> luaH_next + top adjust",
        "lua_gc" => "switch what<=8 + g->gc fields",
        "lua_close" => "g=[L+0x20], mainthread=[g+0xb0] + close loop",
        "lua_newthread" => "state_new call + push type 8 + top += 0x10",
        _ => "",
    }
}

fn check_pattern_at(
    ctx: &Ctx,
    label: &str,
    pattern: &[(u8, bool)],
    expected_rva: u64,
    pattern_offset: usize,
) -> Result<(usize, Option<u64>), Error> {
    let (count, first) = count_pattern_matches(ctx, pattern);
    match (count, first) {
        (1, Some(m)) => {
            let entry = m.saturating_sub(pattern_offset as u64);
            if entry != expected_rva {
                return Err(Error::Signature(format!(
                    "{label}: pattern 命中点 {m:#x} - offset {pattern_offset} = {entry:#x}，期望 {expected_rva:#x}"
                )));
            }
            if ctx.ranges.entry_of(expected_rva) != Some(expected_rva) {
                return Err(Error::Signature(format!(
                    "{label}: rva {expected_rva:#x} 不是 FDE 函数入口"
                )));
            }
            Ok((count, first))
        }
        _ => Err(Error::Signature(format!(
            "{label}: pattern 命中 {count} 处（必须 1），first={:?}，期望 rva {expected_rva:#x}",
            first.map(|a| format!("{a:#x}"))
        ))),
    }
}

pub fn verify(path: &Path, expected: &SignatureV2) -> Result<Analysis, Error> {
    let bytes = std::fs::read(path)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", path.display())))?;
    let ctx = build_ctx(path, &bytes, &elf)?;
    let bid = build_id(&bytes, &elf);
    let bid_mismatch = (bid != expected.build_id).then(|| {
        format!(
            "build_id 不一致（binary={bid}, json={}）",
            expected.build_id
        )
    });
    if expected.format_version != FORMAT_VERSION
        || expected.definition_revision != DEFINITION_REVISION
    {
        return Err(Error::Signature(format!(
            "verify: 版本不一致（json format={} definition={}, 期望 format={FORMAT_VERSION} definition={DEFINITION_REVISION}）",
            expected.format_version, expected.definition_revision
        )));
    }
    let anchor_rva = parse_rva(&expected.anchor.rva)?;
    let backup_rva = parse_rva(&expected.backup_anchor.rva)?;
    let mut report = String::new();
    let _ = writeln!(
        report,
        "# dstjit verify-report\n# build_id={bid}\n# anchor={} rva={anchor_rva:#x}\n# backup={} rva={backup_rva:#x}",
        expected.anchor.name, expected.backup_anchor.name
    );
    let (ac, af) = check_pattern_at(
        &ctx,
        &format!("anchor {}", expected.anchor.name),
        &expected.anchor.pattern,
        anchor_rva,
        0,
    )?;
    let (bc, bf) = check_pattern_at(
        &ctx,
        &format!("backup anchor {}", expected.backup_anchor.name),
        &expected.backup_anchor.pattern,
        backup_rva,
        0,
    )?;
    let measured = (backup_rva as i64 - anchor_rva as i64).abs();
    if measured != expected.anchor_distance {
        return Err(Error::Signature(format!(
            "anchor_distance 不一致（实测 {measured}, json {}，差 {}）",
            expected.anchor_distance,
            measured - expected.anchor_distance
        )));
    }
    let _ = writeln!(
        report,
        "anchor\t{}\t0x{anchor_rva:x}\thits={ac}\tfirst={:#x}\nbackup_anchor\t{}\t0x{backup_rva:x}\thits={bc}\tfirst={:#x}\ndistance={measured}\n# name\thow\trva\toffset\tfde_entry\thits\tpattern_len",
        expected.anchor.name,
        af.unwrap_or(0),
        expected.backup_anchor.name,
        bf.unwrap_or(0),
    );
    for (name, sym) in &expected.symbols {
        let rva = parse_rva(&sym.rva)?;
        let (count, _) = check_pattern_at(&ctx, name, &sym.pattern, rva, sym.pattern_offset)?;
        let offset = rva as i64 - anchor_rva as i64;
        if offset != sym.offset {
            return Err(Error::Signature(format!(
                "{name}: offset 不一致（JSON {}, 实测 {offset}）",
                sym.offset
            )));
        }
        let fde_entry = ctx.ranges.entry_of(rva).unwrap_or(rva);
        if fde_entry != rva {
            return Err(Error::Signature(format!(
                "{name}: rva {rva:#x} 不是 FDE 入口（FDE={fde_entry:#x}）"
            )));
        }
        let _ = writeln!(
            report,
            "{name}\t{}\t0x{rva:x}\t{offset}\t0x{fde_entry:x}\t{count}\t{}",
            sym.how,
            sym.pattern.len()
        );
    }
    if let Some(msg) = bid_mismatch {
        return Err(Error::Signature(format!("verify: {msg}")));
    }
    Ok(Analysis {
        signature: expected.clone(),
        report,
    })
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
    fn golden_fixture_sign_verify_idempotent_and_failures() {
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
            "lua_gettop",
            "lua_type",
            "lua_pushstring",
            "lua_tostring",
            "lua_gettable",
            "lua_settable",
            "lua_newindex",
            "lua_pushvalue",
            "lua_createtable",
            "lua_next",
            "lua_gc",
            "lua_close",
            "lua_newthread",
        ] {
            assert!(a.signature.symbols.contains_key(name), "缺少 {name}");
            assert_eq!(a.signature.symbols[name].pattern_offset, 0);
            assert!(!a.signature.symbols[name].pattern.is_empty());
        }
        assert_eq!(a.signature.symbols.len(), 20);
        let json_a = serde_json::to_string_pretty(&a.signature).unwrap();
        let b = sign(fixture).unwrap();
        let json_b = serde_json::to_string_pretty(&b.signature).unwrap();
        assert_eq!(json_a, json_b, "sign 必须幂等");
        verify(fixture, &a.signature).expect("verify 必须成功");
        let roundtrip: SignatureV2 = serde_json::from_str(&json_a).unwrap();
        verify(fixture, &roundtrip).expect("JSON roundtrip 后 verify 必须成功");
        assert_eq!(roundtrip.anchor_distance, a.signature.anchor_distance);

        // a) 翻转 lua_settop pattern 窗口中一个非通配字节（test esi,esi 的 0x85）。
        let settop = &a.signature.symbols["lua_settop"];
        let settop_rva = parse_rva(&settop.rva).unwrap();
        let ranges = FuncRanges::parse_elf(fixture).unwrap();
        let (_, end) = ranges.range_of(settop_rva).unwrap();
        let mut bytes = std::fs::read(fixture).unwrap();
        let start = settop_rva as usize;
        let end = end as usize;
        let pos = (start..end.saturating_sub(1))
            .find(|&i| bytes[i] == 0x85 && bytes[i + 1] == 0xf6)
            .expect("lua_settop 指纹 test esi,esi");
        let pat_idx = pos - start - settop.pattern_offset;
        assert!(!settop.pattern[pat_idx].1, "翻转字节必须是非通配位");
        bytes[pos] = 0x84;
        let mutated = std::env::temp_dir().join(format!("dstjit-mut-{}.bin", std::process::id()));
        std::fs::write(&mutated, &bytes).unwrap();
        let err = sign(&mutated).expect_err("翻转指纹后 sign 必须失败");
        assert!(
            format!("{err}").contains("lua_settop"),
            "sign 应指出 lua_settop: {err}"
        );
        let err = verify(&mutated, &a.signature).expect_err("翻转后 verify 必须失败");
        assert!(
            format!("{err}").contains("lua_settop"),
            "verify 应指出 lua_settop: {err}"
        );
        let _ = std::fs::remove_file(&mutated);

        // b) JSON 里 rva 改 4 字节：pattern 命中点与期望不符。
        let mut bad = a.signature.clone();
        let rva = parse_rva(&bad.symbols["lua_pcall"].rva).unwrap();
        bad.symbols.get_mut("lua_pcall").unwrap().rva = format!("0x{:x}", rva + 4);
        let err = verify(fixture, &bad).expect_err("rva 改动后 verify 必须失败");
        assert!(
            format!("{err}").contains("lua_pcall"),
            "verify 应指出 lua_pcall: {err}"
        );

        // c) anchor_distance 改一个字节：距离校验失败。
        let mut bad = a.signature.clone();
        bad.anchor_distance += 1;
        let err = verify(fixture, &bad).expect_err("distance 改动后 verify 必须失败");
        assert!(
            format!("{err}").contains("anchor_distance"),
            "应报 anchor_distance: {err}"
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
