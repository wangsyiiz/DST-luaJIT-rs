//! 启动自检：build_id、pattern 唯一性、FDE 入口、双锚距离。
//!
//! 支持冻结签名库（`pattern` 为 `[[byte, wildcard]]`、`how` 为 L1/L2/L3）
//! 与我们的 schema v2（`pattern` 为字符串、`build_id` 为对象）。

use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

use dstjit_common::Error;

use crate::fde::FuncRanges;

#[derive(Debug, Clone, Default)]
pub struct VerifyReport {
    pub build_id: String,
    pub checked_symbols: usize,
    pub checked_hotfixes: usize,
    pub checked_engine_slots: usize,
    pub fde_checked: usize,
    pub errors: Vec<String>,
}

impl VerifyReport {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn check_word(&self) -> &'static str {
        if self.ok() { "ok" } else { "FAILED" }
    }

    pub fn summary(&self) -> String {
        if self.ok() {
            format!(
                "verify: build_id={} check=ok symbols={} hotfixes={} engine_slots={} fde={}",
                self.build_id,
                self.checked_symbols,
                self.checked_hotfixes,
                self.checked_engine_slots,
                self.fde_checked
            )
        } else {
            format!(
                "verify: build_id={} check=FAILED reason={}",
                self.build_id,
                self.errors.join("; ")
            )
        }
    }
}

/// 对目标 exe + 签名库做纯离线检查；不写内存、不起子进程。
pub fn verify_binary(exe: &Path, signatures: &Path) -> Result<VerifyReport, Error> {
    let bytes = std::fs::read(exe)?;
    let exe_sha16 = sha256_hex(&bytes)[..16].to_string();
    let text = std::fs::read_to_string(signatures)?;
    let db: Value =
        serde_json::from_str(&text).map_err(|e| Error::Config(format!("签名库 JSON 非法: {e}")))?;

    let db_sha16 = build_id_sha16(&db).ok_or_else(|| Error::Config("签名库缺 build_id".into()))?;
    let mut report = VerifyReport {
        build_id: db_sha16.clone(),
        ..Default::default()
    };
    if db_sha16 != exe_sha16 {
        report
            .errors
            .push(format!("build_id mismatch: db={db_sha16} exe={exe_sha16}"));
    }

    let anchor = anchor_rva(&db, "anchor");
    let backup = anchor_rva(&db, "backup_anchor");
    let distance = db.get("anchor_distance").and_then(Value::as_i64);
    if let (Some(anchor), Some(backup), Some(distance)) = (anchor, backup, distance) {
        let measured = (backup as i64 - anchor as i64).abs();
        if measured != distance.abs() {
            report.errors.push(format!(
                "anchor distance mismatch: json={} measured={}",
                distance, measured
            ));
        }
    } else {
        report
            .errors
            .push("missing anchor/backup_anchor/anchor_distance".into());
    }

    let ranges = match FuncRanges::parse_elf(exe) {
        Ok(ranges) => Some(ranges),
        Err(e) => {
            report.errors.push(format!("FDE parse failed: {e}"));
            None
        }
    };

    let Some(symbols) = db.get("symbols").and_then(Value::as_object) else {
        report.errors.push("missing symbols".into());
        return Ok(report);
    };

    for (name, symbol) in symbols {
        let Some(rva) = symbol
            .get("rva")
            .and_then(Value::as_str)
            .and_then(parse_hex)
        else {
            report.errors.push(format!("{name}: missing/invalid rva"));
            continue;
        };
        report.checked_symbols += 1;

        let Some(pattern) = symbol.get("pattern").and_then(parse_pattern) else {
            report
                .errors
                .push(format!("{name}: missing/invalid pattern"));
            continue;
        };
        let hits = find_all(&bytes, &pattern);
        if hits.is_empty() {
            report.errors.push(format!("{name}: pattern not found"));
        } else if hits.len() > 1 {
            report
                .errors
                .push(format!("{name}: pattern not unique ({} hits)", hits.len()));
        } else if (hits[0] as u64).abs_diff(rva) > 32 {
            report.errors.push(format!(
                "{name}: pattern hit 0x{:x} far from rva 0x{rva:x}",
                hits[0]
            ));
        }

        let how = symbol.get("how").and_then(Value::as_str).unwrap_or("");
        let needs_fde = matches!(how, "L1" | "L2" | "landmark" | "pattern" | "manual");
        if needs_fde && let Some(ranges) = &ranges {
            if ranges.entry_of(rva) != Some(rva) {
                report
                    .errors
                    .push(format!("{name}: rva 0x{rva:x} is not an FDE entry"));
            } else {
                report.fde_checked += 1;
            }
        }
    }

    if let Some(hotfixes) = db.get("hotfixes").and_then(Value::as_object) {
        for (name, hotfix) in hotfixes {
            let Some(rva) = hotfix
                .get("rva")
                .and_then(Value::as_str)
                .and_then(parse_hex)
            else {
                report
                    .errors
                    .push(format!("hotfix {name}: missing/invalid rva"));
                continue;
            };
            report.checked_hotfixes += 1;
            let Some(pattern) = hotfix.get("pattern").and_then(parse_pattern) else {
                report
                    .errors
                    .push(format!("hotfix {name}: missing/invalid pattern"));
                continue;
            };
            let hits = find_all(&bytes, &pattern);
            if hits.is_empty() {
                report
                    .errors
                    .push(format!("hotfix {name}: pattern not found"));
            } else if hits.len() > 1 {
                report.errors.push(format!(
                    "hotfix {name}: pattern not unique ({} hits)",
                    hits.len()
                ));
            } else if (hits[0] as u64).abs_diff(rva) > 32 {
                report.errors.push(format!(
                    "hotfix {name}: pattern hit 0x{:x} far from rva 0x{rva:x}",
                    hits[0]
                ));
            }
            let how = hotfix
                .get("how")
                .and_then(Value::as_str)
                .unwrap_or("landmark");
            if how != "internal"
                && let Some(ranges) = &ranges
            {
                if ranges.entry_of(rva) != Some(rva) {
                    report
                        .errors
                        .push(format!("hotfix {name}: rva 0x{rva:x} is not an FDE entry"));
                } else {
                    report.fde_checked += 1;
                }
            }
        }
    }

    if let Some(slots) = db.get("engine_slots").and_then(Value::as_object) {
        for (name, slot) in slots {
            let Some(rva) = slot.get("rva").and_then(Value::as_str).and_then(parse_hex) else {
                report
                    .errors
                    .push(format!("engine_slot {name}: missing/invalid rva"));
                continue;
            };
            report.checked_engine_slots += 1;
            let Some(pattern) = slot.get("pattern").and_then(parse_pattern) else {
                report
                    .errors
                    .push(format!("engine_slot {name}: missing/invalid pattern"));
                continue;
            };
            let hits = find_all(&bytes, &pattern);
            if hits.is_empty() {
                report
                    .errors
                    .push(format!("engine_slot {name}: pattern not found"));
            } else if hits.len() > 1 {
                report.errors.push(format!(
                    "engine_slot {name}: pattern not unique ({} hits)",
                    hits.len()
                ));
            } else if (hits[0] as u64).abs_diff(rva) > 32 {
                report.errors.push(format!(
                    "engine_slot {name}: pattern hit 0x{:x} far from rva 0x{rva:x}",
                    hits[0]
                ));
            }
            let how = slot
                .get("how")
                .and_then(Value::as_str)
                .unwrap_or("landmark");
            if how != "internal"
                && let Some(ranges) = &ranges
            {
                if ranges.entry_of(rva) != Some(rva) {
                    report.errors.push(format!(
                        "engine_slot {name}: rva 0x{rva:x} is not an FDE entry"
                    ));
                } else {
                    report.fde_checked += 1;
                }
            }
        }
    }

    Ok(report)
}

fn build_id_sha16(db: &Value) -> Option<String> {
    let build = db.get("build_id")?;
    if let Some(s) = build.as_str() {
        return Some(s.split('+').next().unwrap_or(s).to_string());
    }
    build
        .get("sha16")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn anchor_rva(db: &Value, key: &str) -> Option<u64> {
    db.get(key)?.get("rva")?.as_str().and_then(parse_hex)
}

fn parse_hex(text: &str) -> Option<u64> {
    let t = text.trim();
    let h = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    u64::from_str_radix(&h.replace('_', ""), 16).ok()
}

/// 统一解析冻结库数组模式与 schema v2 字符串模式。
fn parse_pattern(value: &Value) -> Option<Vec<(u8, bool)>> {
    if let Some(text) = value.as_str() {
        let mut out = Vec::new();
        for tok in text.split_whitespace() {
            if tok == "?" || tok == "??" {
                out.push((0, true));
            } else {
                out.push((u8::from_str_radix(tok, 16).ok()?, false));
            }
        }
        return (!out.is_empty()).then_some(out);
    }
    let arr = value.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item.as_array()?;
        let byte = pair.first()?.as_u64()? as u8;
        let wildcard = pair.get(1).and_then(Value::as_bool).unwrap_or(false);
        out.push((byte, wildcard));
    }
    (!out.is_empty()).then_some(out)
}

/// 用 memchr 找第一个固定字节，再逐字节校验通配符。
fn find_all(hay: &[u8], pattern: &[(u8, bool)]) -> Vec<usize> {
    let Some((first_idx, first_byte)) = pattern
        .iter()
        .enumerate()
        .find_map(|(i, (b, wild))| (!*wild).then_some((i, *b)))
    else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    let mut start = 0usize;
    while start < hay.len() {
        let Some(rel) = memchr::memchr(first_byte, &hay[start..]) else {
            break;
        };
        let at = start + rel;
        if at >= first_idx {
            let base = at - first_idx;
            if base + pattern.len() <= hay.len()
                && pattern
                    .iter()
                    .zip(&hay[base..base + pattern.len()])
                    .all(|((b, wild), actual)| *wild || b == actual)
            {
                hits.push(base);
                if hits.len() > 4 {
                    break;
                }
            }
        }
        start = at + 1;
    }
    hits
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_pattern_shapes() {
        let array = serde_json::json!([[0xf3, false], [0x0f, false], [0, true]]);
        let text = serde_json::json!("f3 0f ??");
        assert_eq!(
            parse_pattern(&array),
            Some(vec![(0xf3, false), (0x0f, false), (0, true)])
        );
        assert_eq!(parse_pattern(&text), parse_pattern(&array));
    }

    #[test]
    fn find_all_handles_wildcards() {
        let pattern = vec![(0x48, false), (0x8b, false), (0, true), (0x05, false)];
        assert_eq!(
            find_all(&[0x90, 0x48, 0x8b, 0x7f, 0x05, 0x48], &pattern),
            vec![1]
        );
    }

    #[test]
    fn golden_server_against_frozen_db() {
        let exe = Path::new(
            "/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64",
        );
        let db =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/signatures_server.json");
        if !exe.exists() || !db.exists() {
            eprintln!("skip: golden exe or frozen DB missing");
            return;
        }
        let report = verify_binary(exe, &db).expect("verify");
        eprintln!(
            "verify: build_id={} check={} symbols={} fde={} errors={:?}",
            report.build_id,
            report.check_word(),
            report.checked_symbols,
            report.fde_checked,
            report.errors
        );
        assert!(report.ok(), "verify errors: {:?}", report.errors);
    }
}
