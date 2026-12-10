//! 线索驱动的符号发现引擎。
//!
//! 输入 `clues_server.json`：名字 → 地标串 / 调用关系 / 尺寸 / 立即数。
//! 引擎只做可判定的事：候选集过滤到恰好 1 个、再生成并复核唯一 pattern；
//! 任何歧义或不过滤都返回 `Err`，不猜。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use goblin::elf::Elf;
use serde::{Deserialize, Serialize};

use dstjit_common::Error;

use crate::discover::{self, Ctx};
use crate::fde::FuncRanges;

pub(crate) type Pattern = Vec<(u8, bool)>;
pub(crate) type ClueResolution = (Vec<Resolved>, BTreeMap<u64, Pattern>);
type EntryResolution = (u64, Pattern, String);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CluesFile {
    pub format_version: u32,
    #[serde(default)]
    pub entries: Vec<ClueEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClueEntry {
    pub name: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub landmarks: Vec<String>,
    #[serde(default)]
    pub must_call: Vec<String>,
    #[serde(default)]
    pub must_be_called_by: Vec<String>,
    #[serde(default)]
    pub size: Option<SizeRange>,
    #[serde(default)]
    pub imm: Vec<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SizeRange {
    pub min: u64,
    pub max: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub name: String,
    pub rva: u64,
    pub how: String,
    pub matches: usize,
}

impl CluesFile {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path)?;
        let clues: Self = serde_json::from_str(&text)
            .map_err(|e| Error::Signature(format!("{}: clues JSON 非法: {e}", path.display())))?;
        if clues.format_version != 1 {
            return Err(Error::Signature(format!(
                "{}: 不支持的 clues format_version={}",
                path.display(),
                clues.format_version
            )));
        }
        Ok(clues)
    }
}

/// 一份已建好的文本索引（section、xref、call、reloc）。
pub struct TextIndex<'a> {
    ctx: Ctx<'a>,
}

impl<'a> TextIndex<'a> {
    pub fn new(path: &Path, bytes: &'a [u8], elf: &Elf<'a>) -> Result<Self, Error> {
        Ok(Self {
            ctx: discover::build_ctx(path, bytes, elf)?,
        })
    }
}

/// 公开入口：线索 → 已解析符号（按名字排序）。
pub fn resolve(
    clues: &CluesFile,
    ranges: &FuncRanges,
    text: &TextIndex<'_>,
) -> Result<Vec<Resolved>, Error> {
    resolve_full(clues, ranges, &text.ctx).map(|(resolved, _)| resolved)
}

#[derive(Debug, Clone)]
pub(crate) struct ClueFailure {
    pub name: String,
    pub tier: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ClueSkipped {
    pub name: String,
    pub tier: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClueRun {
    pub resolved: Vec<Resolved>,
    pub patterns: BTreeMap<u64, Pattern>,
    pub failures: Vec<ClueFailure>,
    pub skipped: Vec<ClueSkipped>,
}

pub(crate) fn run(clues: &CluesFile, ranges: &FuncRanges, ctx: &Ctx<'_>) -> Result<ClueRun, Error> {
    let mut seen = BTreeSet::new();
    for e in &clues.entries {
        if e.name.is_empty() {
            return Err(Error::Signature("clues: 空名字".into()));
        }
        if !seen.insert(e.name.clone()) {
            return Err(Error::Signature(format!("clues: 重复名字 {}", e.name)));
        }
    }

    let mut out = ClueRun::default();
    let mut resolved_by_name: BTreeMap<String, u64> = BTreeMap::new();
    let mut failed_names: BTreeSet<String> = BTreeSet::new();
    let mut skipped_names: BTreeSet<String> = BTreeSet::new();
    let mut pending: Vec<&ClueEntry> = Vec::new();
    for entry in &clues.entries {
        if entry.hint.as_deref() == Some("needs_reference_impl") {
            out.skipped.push(ClueSkipped {
                name: entry.name.clone(),
                tier: entry.tier.clone().unwrap_or_default(),
            });
            skipped_names.insert(entry.name.clone());
        } else {
            pending.push(entry);
        }
    }

    loop {
        let mut next_pending = Vec::new();
        let mut progress = false;
        for entry in pending {
            let deps: Vec<&str> = entry
                .must_call
                .iter()
                .chain(entry.must_be_called_by.iter())
                .map(String::as_str)
                .collect();
            let needs_deps = entry.landmarks.is_empty() && !deps.is_empty();
            if let Some(bad) = deps
                .iter()
                .find(|d| failed_names.contains(**d) || skipped_names.contains(**d))
            {
                out.failures.push(ClueFailure {
                    name: entry.name.clone(),
                    tier: entry.tier.clone().unwrap_or_default(),
                    reason: format!("依赖 {bad} 未解析（failed/skipped）"),
                });
                failed_names.insert(entry.name.clone());
                progress = true;
                continue;
            }
            if needs_deps && !deps.iter().all(|d| resolved_by_name.contains_key(*d)) {
                next_pending.push(entry);
                continue;
            }
            match resolve_entry(entry, ranges, ctx, &resolved_by_name) {
                Ok((rva, pattern, how)) => {
                    resolved_by_name.insert(entry.name.clone(), rva);
                    out.patterns.entry(rva).or_insert(pattern);
                    if entry.hint.as_deref() != Some("internal") {
                        out.resolved.push(Resolved {
                            name: entry.name.clone(),
                            rva,
                            how,
                            matches: 1,
                        });
                    }
                    progress = true;
                }
                Err(e) => {
                    out.failures.push(ClueFailure {
                        name: entry.name.clone(),
                        tier: entry.tier.clone().unwrap_or_default(),
                        reason: format!("{e}"),
                    });
                    failed_names.insert(entry.name.clone());
                    progress = true;
                }
            }
        }
        if next_pending.is_empty() {
            break;
        }
        if !progress {
            for entry in next_pending {
                out.failures.push(ClueFailure {
                    name: entry.name.clone(),
                    tier: entry.tier.clone().unwrap_or_default(),
                    reason: "依赖无法解析（存在 failed/skipped 依赖）".into(),
                });
            }
            break;
        }
        pending = next_pending;
    }

    out.resolved.sort_by(|a, b| a.name.cmp(&b.name));
    out.failures.sort_by(|a, b| a.name.cmp(&b.name));
    out.skipped.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub(crate) fn resolve_full(
    clues: &CluesFile,
    ranges: &FuncRanges,
    ctx: &Ctx<'_>,
) -> Result<ClueResolution, Error> {
    let run = run(clues, ranges, ctx)?;
    if let Some(f) = run.failures.first() {
        return Err(Error::Signature(f.reason.clone()));
    }
    Ok((run.resolved, run.patterns))
}

fn resolve_entry(
    entry: &ClueEntry,
    ranges: &FuncRanges,
    ctx: &Ctx<'_>,
    known: &BTreeMap<String, u64>,
) -> Result<EntryResolution, Error> {
    let name = &entry.name;
    let mut filter: Option<BTreeSet<u64>> = None;

    if !entry.landmarks.is_empty() {
        for lm in &entry.landmarks {
            let set = discover::clue_landmark_entry_set(ctx, lm);
            if set.is_empty() {
                return Err(Error::Signature(format!(
                    "clues[{name}]: failed（landmark {lm:?} 无 xref 命中）"
                )));
            }
            filter = Some(match filter {
                None => set,
                Some(prev) => prev.intersection(&set).copied().collect(),
            });
        }
    } else if !entry.must_call.is_empty() || !entry.must_be_called_by.is_empty() {
        for dep in &entry.must_call {
            let target = known
                .get(dep)
                .ok_or_else(|| Error::Signature(format!("clues[{name}]: 依赖 {dep} 未解析")))?;
            let callers = discover::clue_callers_of(ctx, *target);
            filter = intersect_filter(name, "must_call", dep, filter, callers)?;
        }
        for dep in &entry.must_be_called_by {
            let caller = known
                .get(dep)
                .ok_or_else(|| Error::Signature(format!("clues[{name}]: 依赖 {dep} 未解析")))?;
            let callees = discover::clue_callees_of(ctx, *caller);
            filter = intersect_filter(name, "must_be_called_by", dep, filter, callees)?;
        }
    }

    let base: BTreeSet<u64> = filter.unwrap_or_else(|| discover::clue_all_entries(ctx));
    let mut cands: Vec<u64> = base.iter().copied().collect();

    if let Some(sz) = entry.size {
        let before = cands.clone();
        cands.retain(|rva| {
            ranges
                .range_of(*rva)
                .map(|(s, e)| {
                    let len = e - s;
                    len >= sz.min && len <= sz.max
                })
                .unwrap_or(false)
        });
        if cands.is_empty() {
            return Err(Error::Signature(format!(
                "clues[{name}]: failed（被 size[{},{}] 滤掉，候选 {}）",
                sz.min,
                sz.max,
                fmt_candidates(&before)
            )));
        }
    }

    if !entry.imm.is_empty() {
        let before = cands.clone();
        let wanted: Vec<i64> = entry
            .imm
            .iter()
            .map(|s| parse_imm(s))
            .collect::<Result<_, _>>()
            .map_err(|e| Error::Signature(format!("clues[{name}]: {e}")))?;
        cands.retain(|rva| {
            let vals = discover::clue_imm_values(ctx, *rva);
            wanted.iter().all(|v| vals.contains(v))
        });
        if cands.is_empty() {
            return Err(Error::Signature(format!(
                "clues[{name}]: failed（被 imm {:?} 滤掉，候选 {}）",
                entry.imm,
                fmt_candidates(&before)
            )));
        }
    }

    cands.sort_unstable();
    cands.dedup();
    if cands.len() != 1 {
        return Err(Error::Signature(format!(
            "clues[{name}]: ambiguous（{} 个候选: {}）",
            cands.len(),
            fmt_candidates(&cands)
        )));
    }
    let rva = cands[0];
    let pattern = discover::generate_pattern(ctx, rva)
        .map_err(|e| Error::Signature(format!("clues[{name}]: failed（{e}）")))?;
    let (count, first) = discover::count_pattern_matches(ctx, &pattern);
    if count != 1 || first.and_then(|a| ranges.entry_of(a)) != Some(rva) {
        return Err(Error::Signature(format!(
            "clues[{name}]: failed（pattern 命中 {count} 处，first={:?}）",
            first.map(|a| format!("{a:#x}"))
        )));
    }

    let how = match entry.hint.as_deref() {
        Some("landmark" | "callgraph" | "pattern") => entry.hint.clone().unwrap(),
        _ if !entry.landmarks.is_empty() => "landmark".to_string(),
        _ if !entry.must_call.is_empty() || !entry.must_be_called_by.is_empty() => {
            "callgraph".to_string()
        }
        _ => "pattern".to_string(),
    };
    Ok((rva, pattern, how))
}

fn intersect_filter(
    name: &str,
    field: &str,
    dep: &str,
    prev: Option<BTreeSet<u64>>,
    next: BTreeSet<u64>,
) -> Result<Option<BTreeSet<u64>>, Error> {
    if next.is_empty() {
        return Err(Error::Signature(format!(
            "clues[{name}]: failed（{field} {dep} 无匹配函数）"
        )));
    }
    let out = match prev {
        None => next,
        Some(p) => p.intersection(&next).copied().collect(),
    };
    if out.is_empty() {
        return Err(Error::Signature(format!(
            "clues[{name}]: failed（{field} 交集为空，dep={dep}）"
        )));
    }
    Ok(Some(out))
}

fn parse_imm(text: &str) -> Result<i64, Error> {
    let t = text.trim();
    let (neg, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let body = body.strip_prefix("0x").unwrap_or(body);
    let v = if body.starts_with("0x") {
        i64::from_str_radix(body.trim_start_matches("0x"), 16)
    } else if t.contains("0x") {
        i64::from_str_radix(body, 16)
    } else {
        body.parse::<i64>()
    }
    .map_err(|e| Error::Signature(format!("非法 imm {text:?}: {e}")))?;
    Ok(if neg { -v } else { v })
}

fn fmt_candidates(set: &[u64]) -> String {
    if set.is_empty() {
        return "(none)".to_string();
    }
    let list: Vec<String> = set.iter().take(16).map(|a| format!("{a:#x}")).collect();
    if set.len() > 16 {
        format!("{}, ...", list.join(", "))
    } else {
        list.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Option<std::path::PathBuf> {
        let p = std::path::PathBuf::from(
            "/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64",
        );
        p.exists().then_some(p)
    }

    fn clean_clues(base: &CluesFile) -> CluesFile {
        let keep: std::collections::BTreeSet<&str> = discover::EXISTING_V2_SYMBOLS
            .iter()
            .copied()
            .chain(["index2adr_internal", "pushlstring_internal"])
            .collect();
        CluesFile {
            format_version: 1,
            entries: base
                .entries
                .iter()
                .filter(|e| keep.contains(e.name.as_str()))
                .cloned()
                .collect(),
        }
    }

    #[test]
    fn merged_clues_keep_existing_20_and_report_coverage() {
        let Some(path) = fixture() else { return };
        let clues_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../clues_server.json");
        let clues = CluesFile::load(&clues_path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        let ranges = FuncRanges::parse_elf(&path).unwrap();
        let text = TextIndex::new(&path, &bytes, &elf).unwrap();

        let run = run(&clues, &ranges, &text.ctx).unwrap();
        let structural = discover::sign(&path).unwrap();
        let by_name: BTreeMap<&str, &Resolved> =
            run.resolved.iter().map(|r| (r.name.as_str(), r)).collect();
        for name in discover::EXISTING_V2_SYMBOLS {
            let r = by_name
                .get(name)
                .unwrap_or_else(|| panic!("clues 未 resolved 原有符号 {name}"));
            let s = structural.signature.symbols.get(*name).unwrap();
            assert_eq!(format!("0x{:x}", r.rva), s.rva, "{name} rva 不一致");
            assert_eq!(r.how, s.how, "{name} how 不一致");
        }

        let via_clues = discover::sign_with_clues(&path, &clues).unwrap();
        for name in discover::EXISTING_V2_SYMBOLS {
            assert_eq!(
                via_clues.signature.symbols.get(*name),
                structural.signature.symbols.get(*name),
                "{name} JSON 不一致"
            );
        }
        discover::verify(&path, &via_clues.signature).expect("check/verify 复核必须通过");
        let again = discover::sign_with_clues(&path, &clues).unwrap();
        assert_eq!(
            serde_json::to_string_pretty(&via_clues.signature).unwrap(),
            serde_json::to_string_pretty(&again.signature).unwrap(),
            "clues sign 必须幂等"
        );

        let targets = clues
            .entries
            .iter()
            .filter(|e| matches!(e.tier.as_deref(), Some("A" | "B" | "C1")))
            .count();
        let skipped_c2 = run.skipped.iter().filter(|s| s.tier == "C2").count();
        let skipped_m = run.skipped.iter().filter(|s| s.tier == "M").count();
        let overridden_c2 = clues
            .entries
            .iter()
            .filter(|e| e.tier.as_deref() == Some("C2") && e.hint.as_deref() != Some("needs_reference_impl"))
            .count();
        let overridden_m = clues
            .entries
            .iter()
            .filter(|e| e.tier.as_deref() == Some("M") && e.hint.as_deref() != Some("needs_reference_impl"))
            .count();
        assert_eq!(targets, 69);
        assert_eq!(skipped_c2 + overridden_c2, 31);
        assert_eq!(skipped_m + overridden_m, 4);
        assert!(!run.failures.is_empty(), "本单应报告未覆盖条目");
    }

    #[test]
    fn negative_cases() {
        let Some(path) = fixture() else { return };
        let clues_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../clues_server.json");
        let base = clean_clues(&CluesFile::load(&clues_path).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        let ranges = FuncRanges::parse_elf(&path).unwrap();
        let text = TextIndex::new(&path, &bytes, &elf).unwrap();

        let mut ambiguous = base.clone();
        ambiguous.entries.push(ClueEntry {
            name: "neg_ambiguous".into(),
            landmarks: vec!["C stack overflow".into()],
            ..Default::default()
        });
        let err = resolve(&ambiguous, &ranges, &text).unwrap_err().to_string();
        assert!(err.contains("ambiguous"), "{err}");
        assert!(err.contains("neg_ambiguous"), "{err}");

        let mut call_fail = base.clone();
        call_fail.entries.push(ClueEntry {
            name: "neg_call".into(),
            must_call: vec!["luaH_next".into(), "luaG_typeerror".into()],
            ..Default::default()
        });
        let err = resolve(&call_fail, &ranges, &text).unwrap_err().to_string();
        assert!(err.contains("failed") && err.contains("neg_call"), "{err}");

        let mut size_fail = base.clone();
        size_fail.entries.push(ClueEntry {
            name: "neg_size".into(),
            landmarks: vec!["invalid key to 'next'".into()],
            size: Some(SizeRange { min: 1, max: 2 }),
            ..Default::default()
        });
        let err = resolve(&size_fail, &ranges, &text).unwrap_err().to_string();
        assert!(err.contains("size") && err.contains("neg_size"), "{err}");
        assert!(err.contains("0x42a3a0"), "{err}");
    }
}
