//! 参照上游四级调度的函数发现引擎：
//! L1 short_body → L2 micro_windows → L3 clues(A) → L4 fail-closed。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use goblin::elf::Elf;
use iced_x86::{ConstantOffsets, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use dstjit_common::Error;

use crate::clues::CluesFile;
use crate::discover;
use crate::features::{Features, Image, extract_features};

pub const ACCEPT_BEST: f64 = 3.0;
pub const ACCEPT_MARGIN: f64 = 1.5;
pub const VOTE_STEP: f64 = 1.0;
pub const VOTE_CAP: f64 = 8.0;
pub const W_CONST: f64 = 10.0;
pub const W_IMM: f64 = 4.0;
pub const W_SIZE: f64 = 2.0;
pub const W_CALL_STILL: f64 = 1.0;
pub const W_CALL_INLINED: f64 = 0.8;
pub const W_CALL_MISSING: f64 = -0.5;
pub const W_CALL_COVERAGE: f64 = 0.5;
pub const L1_SIZE_LIMIT: u64 = 256;
pub const L1_LEAF_LIMIT: u64 = 128;
pub const L2_MIN_INSNS: usize = 5;
pub const L2_MAX_INSNS: usize = 16;
pub const L2_MIN_NONWILD: usize = 5;
pub const L2_MAX_WINDOWS: usize = 32;
pub const L2_MAX_HITS: usize = 64;

pub type Pattern = Vec<(u8, bool)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineOptions {
    /// C2 专用：target FDE size == source size 时接受 leaf 比例越界的候选。默认开启。
    pub accept_size_equal_c2: bool,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            accept_size_equal_c2: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RefJson {
    functions: Vec<RefJsonFn>,
}

#[derive(Debug, Clone, Deserialize)]
struct RefJsonFn {
    name: String,
    start: String,
    end: String,
    size: u64,
    #[serde(default)]
    strings: Vec<String>,
    #[serde(default)]
    callees: Vec<String>,
}

#[derive(Debug, Clone)]
struct RefFunc {
    start: u64,
    size: u64,
    feature: Features,
    flat: Features,
    callees: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EngineSymbol {
    pub name: String,
    pub rva: Option<u64>,
    pub how: String,
    pub votes: f64,
    pub score: f64,
    pub second: f64,
    pub pattern: Option<Pattern>,
    pub pattern_offset: i64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EngineReport {
    pub symbols: Vec<EngineSymbol>,
    pub resolved: usize,
    pub failed: usize,
    pub l1: usize,
    pub l2: usize,
    pub l3: usize,
    pub c2_resolved: usize,
    pub c2_total: usize,
    pub bottom_up: Vec<(String, u64, String)>,
    pub mode: String,
    pub report: String,
}

impl EngineReport {
    pub fn to_markdown(&self) -> String {
        self.report.clone()
    }
}

pub fn run(
    target_path: &Path,
    ref_json_path: &Path,
    ref_so_path: &Path,
    clues_path: &Path,
) -> Result<EngineReport, Error> {
    run_with_options(
        target_path,
        ref_json_path,
        ref_so_path,
        clues_path,
        EngineOptions::default(),
    )
}

pub fn run_with_options(
    target_path: &Path,
    ref_json_path: &Path,
    ref_so_path: &Path,
    clues_path: &Path,
    opts: EngineOptions,
) -> Result<EngineReport, Error> {
    let target = Image::load(target_path)?;
    let reference = Image::load(ref_so_path)?;
    let refs = load_refs(ref_json_path, &reference)?;
    let clues = CluesFile::load(clues_path)?;
    // 线索锚（A 档增强 + 已认 v2 条目）；L1/L2 结果若与已知锚冲突则拒绝。
    let clue_anchor = resolve_clues(target_path, &clues, false)?;
    let l3_anchor = resolve_clues(target_path, &clues, true)?;

    let mut names: BTreeSet<String> = clues
        .entries
        .iter()
        .filter(|e| e.hint.as_deref() != Some("internal"))
        .map(|e| e.name.clone())
        .collect();
    names.extend(discover::EXISTING_V2_SYMBOLS.iter().map(|s| s.to_string()));
    let names: Vec<String> = names.into_iter().collect();
    let analyst_names: BTreeSet<String> = clues
        .entries
        .iter()
        .filter(|e| matches!(e.tier.as_deref(), Some("A" | "B" | "C1" | "C2" | "M")))
        .map(|e| e.name.clone())
        .collect();
    let c2_names: BTreeSet<String> = clues
        .entries
        .iter()
        .filter(|e| e.tier.as_deref() == Some("C2"))
        .map(|e| e.name.clone())
        .collect();

    let mut out: BTreeMap<String, EngineSymbol> = BTreeMap::new();
    let mut level_reasons: BTreeMap<String, BTreeMap<&'static str, String>> = BTreeMap::new();
    // 自底向上：叶子锚 → 调用者收敛（先于 L1/L2/L3）。
    let bottom = bottom_up(&target, &reference, &refs, &clues, &clue_anchor);
    for (name, (rva, how)) in &bottom.resolved {
        if !names.contains(name) {
            continue;
        }
        out.insert(
            name.clone(),
            EngineSymbol {
                name: name.clone(),
                rva: Some(*rva),
                how: how.clone(),
                votes: 0.0,
                score: 0.0,
                second: 0.0,
                pattern: None,
                pattern_offset: 0,
                reason: None,
            },
        );
    }
    for name in &names {
        if !out.contains_key(name) && ref_key(name).and_then(|k| refs.get(k)).is_none() {
            out.insert(
                name.clone(),
                fail(name, "L4", "参考实现中没有该函数（宏/内联/缺失）"),
            );
        }
    }

    // L1
    for name in &names {
        if out.contains_key(name) {
            continue;
        }
        if let Some(rf) = ref_key(name).and_then(|k| refs.get(k)) {
            let allow_size_equal = opts.accept_size_equal_c2 && c2_names.contains(name);
            let (sym, why) = l1_scan(name, rf, &reference, &target, allow_size_equal)?;
            if let Some(s) = sym {
                if !conflicts_with_clue(name, s.rva, &clue_anchor) {
                    out.insert(name.clone(), s);
                } else {
                    level_reasons
                        .entry(name.clone())
                        .or_default()
                        .insert("L1", "与线索锚冲突".into());
                }
            } else {
                level_reasons
                    .entry(name.clone())
                    .or_default()
                    .insert("L1", why);
            }
        }
    }

    // L2
    for name in &names {
        if out.contains_key(name) {
            continue;
        }
        if let Some(rf) = ref_key(name).and_then(|k| refs.get(k)) {
            let (sym, why) = l2_scan(name, rf, &refs, &reference, &target)?;
            if let Some(s) = sym {
                if !conflicts_with_clue(name, s.rva, &clue_anchor) {
                    out.insert(name.clone(), s);
                } else {
                    level_reasons
                        .entry(name.clone())
                        .or_default()
                        .insert("L2", "与线索锚冲突".into());
                }
            } else {
                level_reasons
                    .entry(name.clone())
                    .or_default()
                    .insert("L2", why);
            }
        }
    }

    // L3: clues 锚兜底（A 档增强 + 已认 v2 条目）
    for (name, rva) in &l3_anchor {
        if !names.contains(name) || out.contains_key(name) {
            continue;
        }
        if target.table.containing(*rva).map(|s| s.address) == Some(*rva) {
            let feature_score = ref_key(name)
                .and_then(|k| refs.get(k))
                .zip(target.feature_at(*rva))
                .map(|(rf, tf)| {
                    let size = if tf.size as f64 >= 0.5 * rf.size as f64
                        && tf.size as f64 <= 3.0 * rf.size as f64
                    {
                        W_SIZE
                    } else {
                        0.0
                    };
                    W_CONST * ratio_strings(&rf.feature, &tf)
                        + W_IMM * ratio_imms(&rf.feature, &tf)
                        + size
                })
                .unwrap_or(0.0);
            out.insert(
                name.clone(),
                EngineSymbol {
                    name: name.clone(),
                    rva: Some(*rva),
                    how: "L3".into(),
                    votes: 0.0,
                    score: feature_score,
                    second: 0.0,
                    pattern: None,
                    pattern_offset: 0,
                    reason: None,
                },
            );
        }
    }

    // L4
    for name in &names {
        if !out.contains_key(name) {
            let r = level_reasons.entry(name.clone()).or_default();
            let reason = format!(
                "L1: {}; L2: {}; L3: {}",
                r.get("L1").cloned().unwrap_or_else(|| "未运行".into()),
                r.get("L2").cloned().unwrap_or_else(|| "未运行".into()),
                r.get("L3").cloned().unwrap_or_else(|| "无 A/回归锚".into())
            );
            out.insert(name.clone(), fail(name, "L4", &reason));
        }
    }

    let mut symbols: Vec<EngineSymbol> = out.into_values().collect();
    symbols.sort_by(|a, b| a.name.cmp(&b.name));
    let resolved = symbols.iter().filter(|s| s.rva.is_some()).count();
    let l1 = symbols.iter().filter(|s| s.how == "L1").count();
    let l2 = symbols.iter().filter(|s| s.how == "L2").count();
    let l3 = symbols.iter().filter(|s| s.how == "L3").count();
    let analyst_resolved = symbols
        .iter()
        .filter(|s| s.rva.is_some() && analyst_names.contains(&s.name))
        .count();
    let a_l1 = symbols
        .iter()
        .filter(|s| s.rva.is_some() && analyst_names.contains(&s.name) && s.how == "L1")
        .count();
    let a_l2 = symbols
        .iter()
        .filter(|s| s.rva.is_some() && analyst_names.contains(&s.name) && s.how == "L2")
        .count();
    let a_l3 = symbols
        .iter()
        .filter(|s| s.rva.is_some() && analyst_names.contains(&s.name) && s.how == "L3")
        .count();
    let c2_resolved = symbols
        .iter()
        .filter(|s| s.rva.is_some() && c2_names.contains(&s.name))
        .count();

    let mut report = String::new();
    let _ = writeln!(
        report,
        "# engine-report\n# target={}\n# reference={}\n# mode={}\n# resolved={resolved} failed={} L1={l1} L2={l2} L3={l3}\n# analyst104 resolved={analyst_resolved}/{} failed={} L1={a_l1} L2={a_l2} L3={a_l3}\n# C2 resolved={c2_resolved}/{} (size_equal={})\n# bottom_up: {}\n# function_table spans={} fde={} cfg_spans={} coverage={:.4}\n# name | how | rva | votes | score | second | pattern_len | reason",
        target_path.display(),
        ref_json_path.display(),
        if opts.accept_size_equal_c2 { "size-equal" } else { "default" },
        symbols.len() - resolved,
        analyst_names.len(),
        analyst_names.len() - analyst_resolved,
        c2_names.len(),
        opts.accept_size_equal_c2,
        bottom
            .resolved
            .iter()
            .map(|(n, (a, h))| format!("{n}@{a:#x}({h})"))
            .collect::<Vec<_>>()
            .join(","),
        target.table.len(),
        target.table.fde_count(),
        target.table.cfg_span_count(),
        target.table.coverage(),
    );
    for s in &symbols {
        let _ = writeln!(
            report,
            "{} | {} | {} | {:.3} | {:.3} | {:.3} | {} | {}",
            s.name,
            s.how,
            s.rva
                .map(|a| format!("0x{a:x}"))
                .unwrap_or_else(|| "-".into()),
            s.votes,
            s.score,
            s.second,
            s.pattern.as_ref().map(|p| p.len()).unwrap_or(0),
            s.reason.clone().unwrap_or_else(|| "-".into())
        );
    }
    Ok(EngineReport {
        failed: symbols.len() - resolved,
        symbols,
        resolved,
        l1,
        l2,
        l3,
        c2_resolved,
        c2_total: c2_names.len(),
        bottom_up: bottom
            .resolved
            .iter()
            .map(|(n, (a, h))| (n.clone(), *a, h.clone()))
            .collect(),
        mode: if opts.accept_size_equal_c2 {
            "size-equal"
        } else {
            "default-strict"
        }
        .to_string(),
        report,
    })
}

fn ref_key(name: &str) -> Option<&str> {
    match name {
        "lua_tostring" => Some("lua_tolstring"),
        "lua_newindex" => Some("lua_settable"),
        _ => Some(name),
    }
}

fn fail(name: &str, level: &str, reason: &str) -> EngineSymbol {
    EngineSymbol {
        name: name.to_string(),
        rva: None,
        how: level.to_string(),
        votes: 0.0,
        score: 0.0,
        second: 0.0,
        pattern: None,
        pattern_offset: 0,
        reason: Some(reason.to_string()),
    }
}

fn load_refs(path: &Path, image: &Image) -> Result<BTreeMap<String, RefFunc>, Error> {
    let text = std::fs::read_to_string(path)?;
    let json: RefJson = serde_json::from_str(&text)
        .map_err(|e| Error::sig(format!("{}: ref JSON 非法: {e}", path.display())))?;
    let mut looks = BTreeMap::new();
    for f in &json.functions {
        let start = parse_hex(&f.start)?;
        let end = parse_hex(&f.end)?;
        let size = if f.size != 0 {
            f.size
        } else {
            end.saturating_sub(start)
        };
        let len = size.min(256) as usize;
        let mut feature = image
            .bytes_at(start, len)
            .map(|code| extract_features(image, code, start, size))
            .unwrap_or_default();
        feature.size = size;
        feature.strings = f.strings.iter().cloned().collect();
        looks.insert(
            f.name.clone(),
            RefFunc {
                start,
                size,
                feature,
                flat: Features::default(),
                callees: f.callees.clone(),
            },
        );
    }
    // flatten1 特征：函数自身 + 一层直接 callee。
    let name_start: BTreeMap<String, u64> =
        looks.iter().map(|(n, r)| (n.clone(), r.start)).collect();
    let names: Vec<String> = looks.keys().cloned().collect();
    for n in names {
        let Some(f) = looks.get(&n).cloned() else {
            continue;
        };
        let mut flat = f.feature.clone();
        for c in &f.callees {
            if let Some(&_cs) = name_start.get(c)
                && let Some(cf) = looks.get(c)
            {
                flat.strings.extend(cf.feature.strings.iter().cloned());
                flat.imms.extend(cf.feature.imms.iter().copied());
            }
        }
        if let Some(slot) = looks.get_mut(&n) {
            slot.flat = flat;
        }
    }
    Ok(looks)
}

fn parse_hex(s: &str) -> Result<u64, Error> {
    let t = s.trim().trim_start_matches("0x");
    u64::from_str_radix(t, 16).map_err(|e| Error::sig(format!("非法地址 {s:?}: {e}")))
}

fn text_bytes(image: &Image) -> Option<(u64, &[u8])> {
    let s = image.sections.iter().find(|s| s.name == ".text")?;
    let off = s.off as usize;
    let end = off.checked_add(s.size as usize)?;
    Some((s.addr, image.bytes.get(off..end)?))
}

fn scan_pattern(image: &Image, pattern: &[(u8, bool)], max_hits: usize) -> Vec<u64> {
    let Some((base, text)) = text_bytes(image) else {
        return Vec::new();
    };
    let plen = pattern.len();
    if plen == 0 || plen > text.len() {
        return Vec::new();
    }
    let anchors: Vec<(usize, u8)> = pattern
        .iter()
        .enumerate()
        .filter(|(_, (_, w))| !*w)
        .take(4)
        .map(|(i, (v, _))| (i, *v))
        .collect();
    let mut hits = Vec::new();
    if let Some(&(_, first)) = anchors.first() {
        let mut start = 0usize;
        while start + plen <= text.len() {
            let Some(pos) = memchr::memchr(first, &text[start..]) else {
                break;
            };
            let p = start + pos;
            if p + plen <= text.len()
                && anchors.iter().all(|&(i, v)| text[p + i] == v)
                && pattern
                    .iter()
                    .enumerate()
                    .all(|(i, (v, w))| *w || text[p + i] == *v)
            {
                hits.push(base + p as u64);
                if hits.len() >= max_hits {
                    break;
                }
            }
            start = p + 1;
        }
    } else {
        for p in 0..=text.len() - plen {
            if pattern
                .iter()
                .enumerate()
                .all(|(i, (v, w))| *w || text[p + i] == *v)
            {
                hits.push(base + p as u64);
                if hits.len() >= max_hits {
                    break;
                }
            }
        }
    }
    hits
}

fn mask_instruction(
    image: &Image,
    code: &[u8],
    insn: &Instruction,
    offs: &ConstantOffsets,
) -> Vec<(u8, bool)> {
    let mut out: Vec<(u8, bool)> = code[..insn.len()].iter().map(|&b| (b, false)).collect();
    let text = image.sections.iter().find(|s| s.name == ".text");
    let (tlo, thi) = text
        .map(|s| (s.addr, s.addr + s.size))
        .unwrap_or((u64::MAX, 0));
    let (mlo, mhi) = image
        .sections
        .iter()
        .filter(|s| {
            s.flags & u64::from(goblin::elf::section_header::SHF_ALLOC) != 0 && s.addr != 0
        })
        .fold((u64::MAX, 0u64), |(lo, hi), s| {
            (lo.min(s.addr), hi.max(s.addr + s.size))
        });
    if offs.displacement_size() > 0 {
        let off = offs.displacement_offset();
        let size = offs.displacement_size();
        let raw = field_value(code, off, size);
        let wild = insn.is_ip_rel_memory_operand()
            || ((size == 4 || size == 8) && (tlo..thi).contains(&raw));
        if wild {
            for b in out.iter_mut().skip(off).take(size) {
                b.1 = true;
            }
        }
    }
    let is_mov = insn.mnemonic() == Mnemonic::Mov;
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
            (mlo..mhi).contains(&v)
        });
    for (off, size) in [
        (offs.immediate_offset(), offs.immediate_size()),
        (offs.immediate_offset2(), offs.immediate_size2()),
    ] {
        if size == 0 {
            continue;
        }
        let branch = (0..insn.op_count()).any(|i| insn.op_kind(i) == OpKind::NearBranch64);
        let raw = field_value(code, off, size);
        let text_raw = (size == 4 || size == 8) && (tlo..thi).contains(&raw);
        if branch || module_imm || text_raw {
            for b in out.iter_mut().skip(off).take(size) {
                b.1 = true;
            }
        }
    }
    out
}

fn field_value(code: &[u8], off: usize, size: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..size {
        v |= (code[off + i] as u64) << (8 * i);
    }
    v
}

fn signature(image: &Image, start: u64, len: usize) -> Option<Pattern> {
    // 预算 len 字节；逐指令扩展，最后一条整条指令若会越过 len 则不收（与原型一致）。
    let fetch = image.bytes_at(start, 256)?;
    let mut dec = Decoder::with_ip(64, fetch, start, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    let mut out = Vec::new();
    while dec.can_decode() {
        let ip = dec.ip();
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            break;
        }
        let off = (ip - start) as usize;
        if off + insn.len() > len || off + insn.len() > fetch.len() {
            break;
        }
        let offs = dec.get_constant_offsets(&insn);
        out.extend(mask_instruction(image, &fetch[off..], &insn, &offs));
    }
    Some(out)
}

fn l1_candidates(image: &Image, rf: &RefFunc) -> Vec<Pattern> {
    let leaf = if rf.size <= L1_SIZE_LIMIT {
        rf.size
    } else {
        L1_LEAF_LIMIT
    } as usize;
    let Some(code) = image.bytes_at(rf.start, leaf) else {
        return Vec::new();
    };
    let raw: Pattern = code.iter().map(|&b| (b, false)).collect();
    let mut out = vec![raw.clone()];
    let mut sizes = vec![leaf];
    for s in [32usize, 24, 16, 12] {
        if s < leaf && s >= 12 {
            sizes.push(s);
        }
    }
    for s in sizes {
        if let Some(sig) = signature(image, rf.start, s)
            && !sig.is_empty()
        {
            out.push(sig);
        }
    }
    if let Some(p) = code.iter().position(|&b| b == 0xe8 || b == 0xe9)
        && p >= 8
    {
        out.push(code[..p].iter().map(|&b| (b, false)).collect());
    }
    let mut seen = BTreeSet::new();
    out.retain(|p| !p.is_empty() && seen.insert(p.clone()));
    out
}

fn l1_scan(
    name: &str,
    rf: &RefFunc,
    reference: &Image,
    target: &Image,
    allow_size_equal: bool,
) -> Result<(Option<EngineSymbol>, String), Error> {
    let candidates = l1_candidates(reference, rf);
    if candidates.is_empty() {
        return Ok((None, "无候选 pattern".into()));
    }
    let mut last = "训练侧无唯一模式".to_string();
    for pat in candidates {
        let train_hits = scan_pattern(reference, &pat, 64);
        if train_hits.is_empty()
            || train_hits
                .iter()
                .any(|h| *h < rf.start || *h >= rf.start + rf.size)
        {
            last = "训练侧模式命中越出原函数".into();
            continue;
        }
        let hits = scan_pattern(target, &pat, 64);
        if hits.is_empty() {
            last = "目标侧无命中".into();
            continue;
        }
        let mut entries: BTreeMap<u64, u64> = BTreeMap::new();
        for h in &hits {
            if let Some(s) = target.table.containing(*h) {
                entries.insert(s.address, s.size);
            }
        }
        let entry = if entries.len() == 1 {
            let Some((&entry, _)) = entries.iter().next() else {
                continue;
            };
            entry
        } else if entries.len() > 1 {
            let leaf = if rf.size <= L1_SIZE_LIMIT {
                rf.size
            } else {
                L1_LEAF_LIMIT
            };
            let mut by = entries
                .iter()
                .map(|(a, z)| (a.abs_diff(leaf), *a, *z))
                .collect::<Vec<_>>();
            by.sort_unstable();
            if by.len() < 2 || by[0].0 == by[1].0 || by[0].0 > 32 {
                last = "多 entry 无法按 leaf 尺寸消歧".into();
                continue;
            }
            by[0].1
        } else {
            continue;
        };
        let tsize = entries.get(&entry).copied().unwrap_or(0);
        let ratio = tsize as f64 / rf.size.max(1) as f64;
        if !(0.4..=2.5).contains(&ratio) && !(allow_size_equal && tsize == rf.size) {
            last = format!("尺寸比例 {ratio:.2} 越界[0.4,2.5]（未开 size-equal）");
            continue;
        }
        let match_addr = hits[0];
        return Ok((
            Some(EngineSymbol {
                name: name.to_string(),
                rva: Some(entry),
                how: "L1".into(),
                votes: 1.0,
                score: pat.len() as f64,
                second: 0.0,
                pattern: Some(pat),
                pattern_offset: entry as i64 - match_addr as i64,
                reason: None,
            }),
            last,
        ));
    }
    Ok((None, last))
}

#[derive(Clone)]
struct Window {
    pattern: Pattern,
    weight: usize,
    match_hits: Vec<u64>,
}

fn decode_masked(image: &Image, start: u64, size: u64) -> Vec<(u64, Instruction, Pattern)> {
    let Some(code) = image.bytes_at(start, size as usize) else {
        return Vec::new();
    };
    let mut dec = Decoder::with_ip(64, code, start, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    let mut out = Vec::new();
    while dec.can_decode() {
        let ip = dec.ip();
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            break;
        }
        let off = (ip - start) as usize;
        if off + insn.len() > code.len() {
            break;
        }
        let offs = dec.get_constant_offsets(&insn);
        let masked = mask_instruction(image, &code[off..], &insn, &offs);
        out.push((ip, insn, masked));
    }
    out
}

fn window_pattern(insns: &[(u64, Instruction, Pattern)]) -> Pattern {
    let mut p = Vec::new();
    for (_, _, m) in insns {
        p.extend_from_slice(m);
    }
    p
}

fn l2_windows(image: &Image, rf: &RefFunc) -> Vec<Window> {
    let decoded = decode_masked(image, rf.start, rf.size);
    let mut segments: Vec<Vec<(u64, Instruction, Pattern)>> = Vec::new();
    let mut cur = Vec::new();
    for row in decoded {
        let m = row.1.mnemonic();
        if m == Mnemonic::Call || m == Mnemonic::Jmp {
            if cur.len() >= L2_MIN_INSNS {
                segments.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            continue; // 切断那条指令丢弃
        }
        cur.push(row);
    }
    if cur.len() >= L2_MIN_INSNS {
        segments.push(cur);
    }
    let mut windows = Vec::new();
    for seg in segments {
        if seg.len() < L2_MIN_INSNS {
            continue;
        }
        for start in 0..=seg.len() - L2_MIN_INSNS {
            for n in L2_MIN_INSNS..=L2_MAX_INSNS.min(seg.len() - start) {
                let slice = &seg[start..start + n];
                let pat = window_pattern(slice);
                let nonwild = pat.iter().filter(|(_, w)| !w).count();
                if nonwild < L2_MIN_NONWILD {
                    continue;
                }
                let calls = slice
                    .iter()
                    .filter(|r| r.1.mnemonic() == Mnemonic::Call)
                    .count();
                let imms = slice
                    .iter()
                    .filter(|r| (0..r.1.op_count()).any(|i| r.1.op_kind(i) == OpKind::Immediate32))
                    .count();
                windows.push(Window {
                    pattern: pat,
                    weight: nonwild + 3 * imms + 2 * calls,
                    match_hits: Vec::new(),
                });
            }
        }
    }
    windows.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then(b.pattern.len().cmp(&a.pattern.len()))
    });
    windows.dedup_by(|a, b| a.pattern == b.pattern);
    windows.truncate(L2_MAX_WINDOWS);
    windows
}

fn l2_scan(
    name: &str,
    rf: &RefFunc,
    refs: &BTreeMap<String, RefFunc>,
    reference: &Image,
    target: &Image,
) -> Result<(Option<EngineSymbol>, String), Error> {
    let mut windows = l2_windows(reference, rf);
    if windows.is_empty() {
        return Ok((None, "切段后无 5..16 条指令且非通配≥5 的窗口".into()));
    }
    for w in &mut windows {
        let hits = scan_pattern(target, &w.pattern, L2_MAX_HITS);
        w.match_hits = hits;
    }
    let mut votes: BTreeMap<u64, BTreeSet<usize>> = BTreeMap::new();
    let mut longest: BTreeMap<u64, (usize, u64, Pattern)> = BTreeMap::new();
    for (wi, w) in windows.iter().enumerate() {
        for h in &w.match_hits {
            if let Some(e) = target.table.containing(*h).map(|s| s.address) {
                votes.entry(e).or_default().insert(wi);
                let slot = longest.entry(e).or_insert((0, *h, w.pattern.clone()));
                if w.pattern.len() > slot.0 {
                    *slot = (w.pattern.len(), *h, w.pattern.clone());
                }
            }
        }
    }
    if votes.is_empty() {
        return Ok((None, "窗口在目标侧无命中".into()));
    }
    let mut compact_scores: BTreeMap<u64, f64> = BTreeMap::new();
    let mut flat_scores: BTreeMap<u64, f64> = BTreeMap::new();
    for (entry, wins) in &votes {
        let Some(tf) = target.feature_at(*entry) else {
            continue;
        };
        let votes_score = (wins.len() as f64 * VOTE_STEP).min(VOTE_CAP);
        let const_score = W_CONST * ratio_strings(&rf.feature, &tf);
        let imm_score = W_IMM * ratio_imms(&rf.feature, &tf);
        let size_score =
            if tf.size as f64 >= 0.5 * rf.size as f64 && tf.size as f64 <= 3.0 * rf.size as f64 {
                W_SIZE
            } else {
                0.0
            };
        let compact = votes_score + const_score + imm_score + size_score;
        let flat_const = W_CONST * ratio_strings(&rf.flat, &tf);
        let flat_imm = W_IMM * ratio_imms(&rf.flat, &tf);
        let call = call_score(rf, refs, &tf, target) * W_CALL_COVERAGE;
        compact_scores.insert(*entry, compact);
        flat_scores.insert(
            *entry,
            votes_score + flat_const + flat_imm + size_score + call,
        );
    }
    let compact = argmax(&compact_scores)?;
    let flat = argmax(&flat_scores)?;
    if let (Some(a), Some(b)) = (compact, flat)
        && a.0 != b.0
    {
        return Ok((None, "compact 与 flatten1 argmax 不一致".into()));
    }
    let chosen = match (compact, flat) {
        (Some(c), Some(_)) => c,
        (Some(c), None) => c,
        (None, Some(f)) => f,
        (None, None) => return Ok((None, "无候选特征".into())),
    };
    let (entry, score, second) = chosen;
    if score < ACCEPT_BEST {
        return Ok((None, format!("best={score:.2} < {ACCEPT_BEST}")));
    }
    if score - second < ACCEPT_MARGIN {
        return Ok((
            None,
            format!("margin {:.2} < {ACCEPT_MARGIN}", score - second),
        ));
    }
    let (_, match_addr, pattern) = longest
        .get(&entry)
        .cloned()
        .unwrap_or((0, entry, Vec::new()));
    Ok((
        Some(EngineSymbol {
            name: name.to_string(),
            rva: Some(entry),
            how: "L2".into(),
            votes: (votes.get(&entry).map(|s| s.len()).unwrap_or(0) as f64 * VOTE_STEP)
                .min(VOTE_CAP),
            score,
            second,
            pattern: Some(pattern),
            pattern_offset: entry as i64 - match_addr as i64,
            reason: None,
        }),
        String::new(),
    ))
}

fn argmax(scores: &BTreeMap<u64, f64>) -> Result<Option<(u64, f64, f64)>, Error> {
    let mut v: Vec<(u64, f64)> = scores.iter().map(|(a, b)| (*a, *b)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    if v.is_empty() {
        return Ok(None);
    }
    let second = v.get(1).map(|x| x.1).unwrap_or(0.0);
    Ok(Some((v[0].0, v[0].1, second)))
}

fn ratio_strings(a: &Features, b: &Features) -> f64 {
    if a.strings.is_empty() {
        0.0
    } else {
        a.strings.intersection(&b.strings).count() as f64 / a.strings.len() as f64
    }
}

fn ratio_imms(a: &Features, b: &Features) -> f64 {
    if a.imms.is_empty() {
        0.0
    } else {
        a.imms.intersection(&b.imms).count() as f64 / a.imms.len() as f64
    }
}

fn call_score(
    rf: &RefFunc,
    refs: &BTreeMap<String, RefFunc>,
    tf: &Features,
    target: &Image,
) -> f64 {
    if rf.callees.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0;
    for c in &rf.callees {
        let Some(cf) = refs.get(c) else { continue };
        let mut still = false;
        for call in &tf.calls_internal {
            if let Some(span) = target.table.containing(*call)
                && let Some(callee_tf) = target.feature_at(span.address)
                && (ratio_strings(&cf.feature, &callee_tf) >= 0.5
                    || ratio_imms(&cf.feature, &callee_tf) >= 0.5)
            {
                still = true;
                break;
            }
        }
        if still {
            sum += W_CALL_STILL;
        } else if ratio_strings(&cf.feature, tf) >= 0.5 || ratio_imms(&cf.feature, tf) >= 0.5 {
            sum += W_CALL_INLINED;
        } else {
            sum += W_CALL_MISSING;
        }
    }
    sum
}

fn resolve_clues(
    target_path: &Path,
    clues: &CluesFile,
    only_l3: bool,
) -> Result<BTreeMap<String, u64>, Error> {
    let filtered = CluesFile {
        format_version: clues.format_version,
        entries: clues
            .entries
            .iter()
            .filter(|e| {
                !only_l3
                    || e.tier.as_deref() == Some("A")
                    || discover::EXISTING_V2_SYMBOLS.contains(&e.name.as_str())
                    || e.hint.as_deref() == Some("internal")
            })
            .cloned()
            .collect(),
    };
    if filtered.entries.is_empty() {
        return Ok(BTreeMap::new());
    }
    let bytes = std::fs::read(target_path)?;
    let elf = Elf::parse(&bytes).map_err(|e| {
        Error::Other(format!(
            "不是有效的 ELF 文件 {}: {e}",
            target_path.display()
        ))
    })?;
    let ctx = discover::build_ctx(target_path, &bytes, &elf)?;
    let run = crate::clues::run(&filtered, &ctx.ranges, &ctx)?;
    Ok(run.resolved.into_iter().map(|r| (r.name, r.rva)).collect())
}

fn conflicts_with_clue(name: &str, rva: Option<u64>, anchors: &BTreeMap<String, u64>) -> bool {
    match (rva, anchors.get(name)) {
        (Some(a), Some(b)) => a != *b,
        _ => false,
    }
}

pub fn sign(
    target_path: &Path,
    ref_json_path: &Path,
    ref_so_path: &Path,
    clues_path: &Path,
    opts: EngineOptions,
) -> Result<discover::Analysis, Error> {
    let report = run_with_options(target_path, ref_json_path, ref_so_path, clues_path, opts)?;
    let bytes = std::fs::read(target_path)?;
    let elf = Elf::parse(&bytes)
        .map_err(|e| Error::Other(format!("不是有效的 ELF 文件 {}: {e}", target_path.display())))?;
    let ctx = discover::build_ctx(target_path, &bytes, &elf)?;
    let bid = discover::build_id(&bytes, &elf);
    let mut syms: BTreeMap<String, (u64, String)> = BTreeMap::new();
    let mut patterns: BTreeMap<u64, Vec<(u8, bool)>> = BTreeMap::new();
    for s in &report.symbols {
        let Some(rva) = s.rva else { continue };
        syms.insert(s.name.clone(), (rva, s.how.clone()));
        if let std::collections::btree_map::Entry::Vacant(e) = patterns.entry(rva) {
            let mut pat = discover::generate_pattern(&ctx, rva).ok();
            if pat.is_none() {
                // 短函数整段字节可能唯一（例如 lua_error 20B）；签名生成器因通配反而多命中。
                let max = ctx
                    .ranges
                    .range_of(rva)
                    .map(|(s, e)| (e - s) as usize)
                    .unwrap_or(64);
                for n in [max.min(256), 20, 24, 32, 48, 64, 96, 128] {
                    if n == 0 {
                        continue;
                    }
                    if let Some(raw) = ctx.bytes_at(rva, n) {
                        let candidate: Vec<(u8, bool)> = raw.iter().map(|b| (*b, false)).collect();
                        let (count, first) = discover::count_pattern_matches(&ctx, &candidate);
                        if count == 1 && first.and_then(|a| ctx.ranges.entry_of(a)) == Some(rva) {
                            pat = Some(candidate);
                            break;
                        }
                    }
                }
            }
            let pat = pat.ok_or_else(|| {
                Error::sig(format!("{}: 冻结 pattern 失败（含整段 raw 回退）", s.name))
            })?;
            let (count, first) = discover::count_pattern_matches(&ctx, &pat);
            if count != 1 || first.and_then(|a| ctx.ranges.entry_of(a)) != Some(rva) {
                return Err(Error::sig(format!(
                    "{}: 冻结 pattern 复核失败（matches={count}, first={:?}）",
                    s.name,
                    first.map(|a| format!("{a:#x}"))
                )));
            }
            e.insert(pat);
        }
    }
    let extra = format!(
        "# engine: mode={} reference_json={} reference_so={}\n{}",
        report.mode,
        ref_json_path.display(),
        ref_so_path.display(),
        report.report
    );
    let mut analysis = discover::finish_sign(&ctx, bid, syms, &mut patterns, extra)?;
    analysis.signature.engine = Some(discover::EngineMeta {
        reference_json_sha256: sha256_file(ref_json_path)?,
        reference_so_sha256: sha256_file(ref_so_path)?,
        mode: report.mode,
    });
    Ok(analysis)
}


#[derive(Default)]
struct CallGraph {
    callers: BTreeMap<u64, BTreeSet<u64>>,
    callees: BTreeMap<u64, BTreeSet<u64>>,
}

fn build_call_graph(image: &Image) -> CallGraph {
    let mut g = CallGraph::default();
    for span in image.table.spans() {
        for insn in insns_of(image, span.address) {
            if !matches!(insn.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
                || insn.op_count() == 0
                || insn.op_kind(0) != OpKind::NearBranch64
            {
                continue;
            }
            let t = insn.near_branch64();
            if let Some(ts) = image.table.containing(t) {
                g.callers.entry(ts.address).or_default().insert(span.address);
                g.callees.entry(span.address).or_default().insert(ts.address);
            }
        }
    }
    g
}

fn clues_entry<'a>(clues: &'a CluesFile, name: &str) -> Option<&'a crate::clues::ClueEntry> {
    clues.entries.iter().find(|e| e.name == name)
}

fn size_ok(image: &Image, entry: u64, clues: &CluesFile, name: &str) -> bool {
    let Some(e) = clues_entry(clues, name) else {
        return true;
    };
    let Some(sz) = e.size else { return true };
    image
        .table
        .containing(entry)
        .map(|s| s.size >= sz.min && s.size <= sz.max)
        .unwrap_or(false)
}

fn l1_leaf(
    name: &str,
    refs: &BTreeMap<String, RefFunc>,
    reference: &Image,
    target: &Image,
) -> Option<u64> {
    let key = ref_key(name)?;
    let rf = refs.get(key)?;
    l1_scan(name, rf, reference, target, false)
        .ok()
        .and_then(|(s, _)| s)
        .and_then(|s| s.rva)
}

fn string_host(image: &Image, needle: &str) -> Option<u64> {
    let nb = needle.as_bytes();
    let mut occ = Vec::new();
    for sec in &image.sections {
        if sec.flags & u64::from(goblin::elf::section_header::SHF_EXECINSTR) != 0 {
            continue;
        }
        let Some(data) = image.bytes.get(sec.off as usize..(sec.off + sec.size) as usize) else {
            continue;
        };
        if data.len() < nb.len() {
            continue;
        }
        for i in 0..=data.len() - nb.len() {
            if &data[i..i + nb.len()] == nb {
                occ.push(sec.addr + i as u64);
            }
        }
    }
    if occ.is_empty() {
        return None;
    }
    let mut hosts = BTreeSet::new();
    for span in image.table.spans() {
        for insn in insns_of(image, span.address) {
            if insn.is_ip_rel_memory_operand() && occ.contains(&insn.ip_rel_memory_address()) {
                hosts.insert(span.address);
            }
        }
    }
    if hosts.len() == 1 {
        hosts.into_iter().next()
    } else {
        None
    }
}


fn insns_of(image: &Image, entry: u64) -> Vec<Instruction> {
    let Some(span) = image.table.containing(entry) else {
        return Vec::new();
    };
    let len = span.size.min(256) as usize;
    let Some(code) = image.bytes_at(entry, len) else {
        return Vec::new();
    };
    let mut dec = Decoder::with_ip(64, code, entry, DecoderOptions::NONE);
    let mut insn = Instruction::default();
    let mut out = Vec::new();
    while dec.can_decode() {
        dec.decode_out(&mut insn);
        if insn.is_invalid() {
            break;
        }
        out.push(insn);
    }
    out
}

fn has_call(insns: &[Instruction], target: u64) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Call
            && i.op_count() > 0
            && i.op_kind(0) == OpKind::NearBranch64
            && i.near_branch64() == target
    })
}

fn has_call_or_jmp(insns: &[Instruction], target: u64) -> bool {
    insns.iter().any(|i| {
        matches!(i.mnemonic(), Mnemonic::Call | Mnemonic::Jmp)
            && i.op_count() > 0
            && i.op_kind(0) == OpKind::NearBranch64
            && i.near_branch64() == target
    })
}

fn has_sub_imm(insns: &[Instruction], v: i64) -> bool {
    insns.iter().any(|i| i.mnemonic() == Mnemonic::Sub && discover::imm_is(i, v))
}

fn has_cmp_imm(insns: &[Instruction], v: i64) -> bool {
    insns.iter().any(|i| i.mnemonic() == Mnemonic::Cmp && discover::imm_is(i, v))
}

fn has_setbe(insns: &[Instruction]) -> bool {
    insns.iter().any(|i| i.mnemonic() == Mnemonic::Setbe)
}

fn has_cmovne(insns: &[Instruction]) -> bool {
    insns.iter().any(|i| i.mnemonic() == Mnemonic::Cmovne)
}

fn has_mem_load_disp(insns: &[Instruction], disp: u64) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Mov
            && i.op_count() == 2
            && i.op_kind(1) == OpKind::Memory
            && i.memory_displacement64() == disp
    })
}

fn has_mem_store_disp(insns: &[Instruction], disp: u64) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Mov
            && i.op_count() == 2
            && i.op_kind(0) == OpKind::Memory
            && i.memory_displacement64() == disp
    })
}

fn has_add_reg_imm(insns: &[Instruction], v: i64) -> bool {
    insns
        .iter()
        .any(|i| i.mnemonic() == Mnemonic::Add && discover::imm_is(i, v))
}


fn has_sub_reg_imm(insns: &[Instruction], v: i64) -> bool {
    insns
        .iter()
        .any(|i| i.mnemonic() == Mnemonic::Sub && discover::imm_is(i, v))
}

fn has_mem_imm_cmp(insns: &[Instruction], disp: u64, v: u32) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Cmp
            && i.op_count() == 2
            && i.op_kind(0) == OpKind::Memory
            && i.memory_displacement64() == disp
            && match i.op_kind(1) {
                OpKind::Immediate32 => i.immediate32() == v,
                OpKind::Immediate8to32 => i.immediate8to32() as u32 == v,
                OpKind::Immediate8 => i.immediate8() as u32 == v,
                _ => false,
            }
    })
}

fn has_mem_byte_cmp0(insns: &[Instruction], disp: u64) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Cmp
            && i.op_count() == 2
            && i.op_kind(0) == OpKind::Memory
            && i.memory_displacement64() == disp
            && i.memory_size() == iced_x86::MemorySize::UInt8
            && matches!(i.op_kind(1), OpKind::Immediate8 | OpKind::Immediate8to32)
            && i.immediate8() == 0
    })
}

fn has_tt_store(insns: &[Instruction], tt: u32) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Mov
            && i.op_count() == 2
            && i.op_kind(0) == OpKind::Memory
            && i.memory_displacement64() == 8
            && ((i.op_kind(1) == OpKind::Immediate32 && i.immediate32() == tt)
                || (i.op_kind(1) == OpKind::Immediate8 && i.immediate8() as u32 == tt))
    })
}

fn has_top_add(insns: &[Instruction], disp: u64, v: i64) -> bool {
    insns.iter().any(|i| {
        i.mnemonic() == Mnemonic::Add
            && i.op_count() == 2
            && i.op_kind(0) == OpKind::Memory
            && i.memory_displacement64() == disp
            && discover::imm_is(i, v)
    })
}

fn unique_min_size(image: &Image, mut cands: Vec<u64>) -> Option<u64> {
    cands.sort_unstable();
    cands.dedup();
    let mut by: Vec<(u64, u64)> = cands
        .into_iter()
        .filter_map(|a| image.table.containing(a).map(|s| (s.size, a)))
        .collect();
    by.sort_unstable();
    if by.len() == 1 {
        return Some(by[0].1);
    }
    if by.len() >= 2 && by[0].0 < by[1].0 {
        Some(by[0].1)
    } else {
        None
    }
}

struct BottomUp {
    /// 目标名字 → (rva, how)
    resolved: BTreeMap<String, (u64, String)>,
}

fn bottom_up(
    target: &Image,
    reference: &Image,
    refs: &BTreeMap<String, RefFunc>,
    clues: &CluesFile,
    clue_anchor: &BTreeMap<String, u64>,
) -> BottomUp {
    let mut leaves: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut resolved: BTreeMap<String, (u64, String)> = BTreeMap::new();

    // 叶子锚：参考 L1 可直接认到的 4 个 + tag_error 用串；index2adr 优先用 clues internal 锚。
    for name in ["index2adr", "luaG_errormsg", "luaS_newlstr", "luaO_pushvfstring"] {
        if let Some(rva) = l1_leaf(name, refs, reference, target) {
            leaves.entry(name).or_insert(rva);
        }
    }
    if let Some(rva) = clue_anchor.get("index2adr_internal").copied() {
        leaves.insert("index2adr", rva);
    }
    if let Some(rva) = string_host(target, "bad argument #%d to '%s' (%s)") {
        leaves.insert("tag_error", rva);
    }
    if let Some(rva) = string_host(target, "string length overflow") {
        leaves.insert("luaO_pushvfstring", rva);
    }

    // helper 锚：调用者收敛需要它们。
    for name in [
        "lua_type",
        "lua_toboolean",
        "lua_touserdata",
        "luaL_buffinit",
        "luaL_addlstring",
        "luaL_addstring",
        "luaL_pushresult",
        "lua_tolstring",
        "luaL_error",
    ] {
        if let Some(rva) = l1_leaf(name, refs, reference, target) {
            leaves.entry(name).or_insert(rva);
        }
    }
    let graph = build_call_graph(target);

    // 第 1 层前的 5 条已核实线索：按形状直接找。
    for span in target.table.spans().iter().filter(|s| {
        s.address >= target
            .sections
            .iter()
            .find(|s| s.name == ".text")
            .map(|s| s.addr)
            .unwrap_or(0)
    }) {
        let entry = span.address;
        let ins = insns_of(target, entry);
        if ins.is_empty() {
            continue;
        }
        if let Some(idx) = leaves.get("index2adr").copied() {
            // lua_isstring: index2adr → type-3 ∈{3,4} via sub/cmp/setbe
            if has_call(&ins, idx)
                && has_sub_imm(&ins, 3)
                && has_cmp_imm(&ins, 1)
                && has_setbe(&ins)
            {
                resolved.entry("lua_isstring".into()).or_insert((entry, "L0".into()));
            }
            // lua_topointer: index2adr + lua_touserdata + type 分支
            if let Some(tu) = leaves.get("lua_touserdata").copied()
                && has_call(&ins, idx)
                && has_call_or_jmp(&ins, tu)
                && has_cmp_imm(&ins, 7)
                && has_cmp_imm(&ins, 2)
                && has_sub_imm(&ins, 5)
                && has_cmp_imm(&ins, 1)
                && has_cmp_imm(&ins, 8)
                && size_ok(target, entry, clues, "lua_topointer")
            {
                resolved.entry("lua_topointer".into()).or_insert((entry, "L0".into()));
            }
            // lua_insert / lua_remove: index2adr + 上/下搬移形状
            let fm16 = u64::MAX - 15;
            let fm32 = u64::MAX - 31;
            if has_call(&ins, idx)
                && has_mem_load_disp(&ins, fm16)
                && has_mem_store_disp(&ins, 0x10)
                && has_sub_reg_imm(&ins, 0x10)
                && size_ok(target, entry, clues, "lua_insert")
            {
                resolved.entry("lua_insert".into()).or_insert((entry, "L0".into()));
            }
            if has_call(&ins, idx)
                && has_add_reg_imm(&ins, 0x10)
                && has_mem_store_disp(&ins, fm32)
                && has_sub_reg_imm(&ins, 0x10)
                && has_mem_store_disp(&ins, 0x10)
                && size_ok(target, entry, clues, "lua_remove")
            {
                resolved.entry("lua_remove".into()).or_insert((entry, "L0".into()));
            }
            // func chunkname: type==6 + 0xa != 0；set 版还调 luaS_newlstr
            if has_call(&ins, idx)
                && has_mem_imm_cmp(&ins, 8, 6)
                && has_mem_byte_cmp0(&ins, 0xa)
                && let Some(newlstr) = leaves.get("luaS_newlstr").copied()
            {
                if has_call(&ins, newlstr) {
                    resolved.entry("lua_setfuncchunkname".into()).or_insert((entry, "L0".into()));
                } else if has_mem_load_disp(&ins, 0x78) && has_cmovne(&ins) {
                    resolved.entry("lua_getfuncchunkname".into()).or_insert((entry, "L0".into()));
                }
            }
        }
        if let Some(newlstr) = leaves.get("luaS_newlstr").copied() {
            // lua_pushlstring: GC gate + luaS_newlstr + tt=4 + top+=16
            if has_call(&ins, newlstr)
                && has_mem_byte_cmp0(&ins, 0xc0)
                && has_tt_store(&ins, 4)
                && has_top_add(&ins, 0x10, 0x10)
                && size_ok(target, entry, clues, "lua_pushlstring")
            {
                resolved.entry("lua_pushlstring".into()).or_insert((entry, "L0".into()));
            }
        }
    }

    // 第 1 层：调用者收敛
    let callers = |t: u64| graph.callers.get(&t).cloned().unwrap_or_default();
    let callees = |e: u64| graph.callees.get(&e).cloned().unwrap_or_default();

    let lua_l_error = leaves.get("luaL_error").copied();

    if let Some(errmsg) = leaves.get("luaG_errormsg").copied() {
        let mut cands: Vec<u64> = callers(errmsg).into_iter().collect();
        if let Some(le) = lua_l_error {
            let called = callees(le);
            cands.retain(|e| called.contains(e));
        }
        cands.retain(|e| size_ok(target, *e, clues, "lua_error"));
        if let Some(rva) = unique_min_size(target, cands) {
            resolved.insert("lua_error".into(), (rva, "L1".into()));
        }
    }

    if let Some(vf) = leaves.get("luaO_pushvfstring").copied() {
        let mut cands: Vec<u64> = callers(vf).into_iter().collect();
        if let Some(le) = lua_l_error {
            let called = callees(le);
            cands.retain(|e| called.contains(e));
        }
        cands.retain(|e| size_ok(target, *e, clues, "lua_pushvfstring"));
        if let Some(rva) = unique_min_size(target, cands) {
            resolved.insert("lua_pushvfstring".into(), (rva, "L1".into()));
        }
    }

    if let (Some(tag), Some(tb)) = (
        leaves.get("tag_error").copied(),
        leaves.get("lua_toboolean").copied(),
    ) {
        let a = callers(tag);
        let b = callers(tb);
        let mut cands: Vec<u64> = a.intersection(&b).copied().collect();
        cands.retain(|e| size_ok(target, *e, clues, "luaL_checkboolean"));
        if let Some(rva) = unique_min_size(target, cands) {
            resolved.insert("luaL_checkboolean".into(), (rva, "L1".into()));
            let opt: Vec<u64> = callers(rva).into_iter().collect();
            if let Some(o) = unique_min_size(target, opt)
                && size_ok(target, o, clues, "luaL_optboolean")
            {
                resolved.insert("luaL_optboolean".into(), (o, "L1".into()));
            }
        }
    }

    // luaL_gsub：对 helper 调用边计分（≥2），取唯一最高分。
    let gsub_helpers: Vec<u64> = [
        "luaL_buffinit",
        "luaL_addlstring",
        "luaL_addstring",
        "luaL_pushresult",
        "lua_tolstring",
    ]
    .iter()
    .filter_map(|n| leaves.get(n).copied())
    .collect();
    if gsub_helpers.len() >= 2 {
        let required: Vec<u64> = ["luaL_buffinit", "luaL_addlstring", "luaL_pushresult"]
            .iter()
            .filter_map(|n| leaves.get(n).copied())
            .collect();
        let mut scores: BTreeMap<u64, usize> = BTreeMap::new();
        for span in target.table.spans() {
            let e = span.address;
            if !size_ok(target, e, clues, "luaL_gsub") {
                continue;
            }
            let cs = callees(e);
            let score = gsub_helpers.iter().filter(|h| cs.contains(*h)).count();
            let has_required = required.len() >= 3 && required.iter().all(|h| cs.contains(h));
            if score >= 2 && has_required {
                scores.insert(e, score);
            }
        }
        let mut v: Vec<(usize, u64)> = scores.into_iter().map(|(e, s)| (s, e)).collect();
        v.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        if v.len() == 1 || (v.len() >= 2 && v[0].0 > v[1].0) {
            resolved.insert("luaL_gsub".into(), (v[0].1, "L1".into()));
        }
    }

    BottomUp { resolved }
}

fn sha256_file(path: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(path)?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_constants_are_pinned() {
        assert_eq!(ACCEPT_BEST, 3.0);
        assert_eq!(ACCEPT_MARGIN, 1.5);
        assert_eq!(VOTE_STEP, 1.0);
        assert_eq!(VOTE_CAP, 8.0);
        assert_eq!(W_CONST, 10.0);
        assert_eq!(W_IMM, 4.0);
        assert_eq!(W_SIZE, 2.0);
        assert_eq!(W_CALL_STILL, 1.0);
        assert_eq!(W_CALL_INLINED, 0.8);
        assert_eq!(W_CALL_MISSING, -0.5);
        assert_eq!(W_CALL_COVERAGE, 0.5);
    }
}
