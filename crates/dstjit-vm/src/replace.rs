//! `ReplaceApis` v1：逐 API 装钩 + anchor 特殊处理 + 全量回滚。
//!
//! 与上游一致的三条硬规矩（`GameLuaContextImpl.hpp:367-475` 的精神）：
//! 1. 钩的是函数体入口，不是导出槽指针；
//! 2. anchor（`lua_newstate`）只装一次、跨切换保留，trampoline 缓存为
//!    `native_new_state`；
//! 3. 任一条失败 ⇒ 非 anchor 全量回滚；撤不掉的记进
//!    [`ReplaceError::replaced_targets`]。

use dstjit_common::Error;
use dstjit_sig::{How, SignatureDb};

use crate::seams::{EmptyApiTable, HookHandle, HookInstaller, LuaApiTable};

/// 成功的接管结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplaceOutcome {
    /// 已装上的 `(name, site)`，按签名库符号顺序。
    pub replaced: Vec<(String, usize)>,
    /// anchor 的 site（若签名库里有 anchor）。
    pub anchor: Option<usize>,
    /// anchor 的 trampoline（`native_new_state`）。
    pub native_new_state: Option<usize>,
}

/// 失败结果：`replaced_targets` 是撤不掉、仍停留在补丁态的目标。
#[derive(Debug, thiserror::Error)]
#[error("replace_apis 失败: {message}; 未复原目标={replaced_targets:?}")]
pub struct ReplaceError {
    pub message: String,
    pub replaced_targets: Vec<(String, usize)>,
}

/// 用默认 replacement stub 接管。
pub fn replace_apis(
    db: &SignatureDb,
    base: u64,
    installer: &dyn HookInstaller,
) -> Result<ReplaceOutcome, ReplaceError> {
    replace_apis_with_table(db, base, installer, &EmptyApiTable)
}

/// 用给定的 `LuaApiTable` 解析每个 API 的 replacement 地址。
pub fn replace_apis_with_table(
    db: &SignatureDb,
    base: u64,
    installer: &dyn HookInstaller,
    table: &dyn LuaApiTable,
) -> Result<ReplaceOutcome, ReplaceError> {
    let mut installed: Vec<InstalledRecord> = Vec::new();
    let mut replaced = Vec::new();
    let mut anchor = None;
    let mut native_new_state = None;

    for (name, symbol) in &db.symbols {
        if symbol.how == How::Internal {
            continue;
        }
        let rva = match parse_rva(&symbol.rva) {
            Some(rva) => rva,
            None => {
                return Err(rollback(
                    installer,
                    installed,
                    Vec::new(),
                    format!("{name}: 非法 rva {:?}", symbol.rva),
                ));
            }
        };
        let site = match target_addr(base, rva) {
            Ok(site) => site,
            Err(e) => {
                return Err(rollback(
                    installer,
                    installed,
                    Vec::new(),
                    format!("{name}: {e}"),
                ));
            }
        };
        let replacement = table.resolve(name).unwrap_or_else(replacement_stub);
        let is_anchor = name == &db.anchor.name || name == "lua_newstate";

        if is_anchor {
            if let Some(trampoline) = installer.installed_trampoline(site) {
                // 已装过：保留旧钩，只刷新缓存的 native_new_state。
                anchor = Some(site);
                native_new_state = Some(trampoline);
                replaced.push((name.clone(), site));
                continue;
            }
            match installer.install(site, replacement) {
                Ok(hook) => {
                    anchor = Some(site);
                    native_new_state = Some(hook.trampoline);
                    replaced.push((name.clone(), site));
                    installed.push(InstalledRecord {
                        name: name.clone(),
                        site,
                        handle: hook.handle,
                        is_anchor: true,
                    });
                }
                Err(e) => {
                    return Err(rollback(
                        installer,
                        installed,
                        Vec::new(),
                        format!("install anchor {name} at 0x{site:x}: {e}"),
                    ));
                }
            }
            continue;
        }

        // 非 anchor：已装过就先 revert，绝不叠补丁。
        if installer.installed_trampoline(site).is_some()
            && let Err(e) = installer.revert_target(site)
        {
            return Err(rollback(
                installer,
                installed,
                vec![(name.clone(), site)],
                format!("revert existing {name} at 0x{site:x}: {e}"),
            ));
        }
        match installer.install(site, replacement) {
            Ok(hook) => {
                replaced.push((name.clone(), site));
                installed.push(InstalledRecord {
                    name: name.clone(),
                    site,
                    handle: hook.handle,
                    is_anchor: false,
                });
            }
            Err(e) => {
                return Err(rollback(
                    installer,
                    installed,
                    Vec::new(),
                    format!("install {name} at 0x{site:x}: {e}"),
                ));
            }
        }
    }

    Ok(ReplaceOutcome {
        replaced,
        anchor,
        native_new_state,
    })
}

/// 只解析地址并打印计划用：跳过 internal，不写任何内存。
pub fn plan_apis(db: &SignatureDb, base: u64) -> Result<Vec<(String, usize)>, Error> {
    let mut plan = Vec::new();
    for (name, symbol) in &db.symbols {
        if symbol.how == How::Internal {
            continue;
        }
        let rva = parse_rva(&symbol.rva)
            .ok_or_else(|| Error::Config(format!("{name}: 非法 rva {:?}", symbol.rva)))?;
        let address = base
            .checked_add(rva)
            .ok_or_else(|| Error::Config(format!("{name}: base+rva 溢出")))?;
        let site = usize::try_from(address)
            .map_err(|_| Error::Config(format!("{name}: 地址 0x{address:x} 超出 usize")))?;
        plan.push((name.clone(), site));
    }
    Ok(plan)
}

/// 默认 replacement：v1 只装钩，不执行分派。
extern "C" fn replacement_stub_fn() -> i32 {
    0
}

/// 默认 replacement 地址。
pub fn replacement_stub() -> usize {
    replacement_stub_fn as *const () as usize
}

struct InstalledRecord {
    name: String,
    site: usize,
    handle: HookHandle,
    is_anchor: bool,
}

fn rollback(
    installer: &dyn HookInstaller,
    installed: Vec<InstalledRecord>,
    mut unreverted: Vec<(String, usize)>,
    message: String,
) -> ReplaceError {
    for record in installed.into_iter().rev() {
        if record.is_anchor {
            // anchor 只装一次、跨切换保留；失败回滚时不动它。
            continue;
        }
        if installer.revert(record.handle).is_err() {
            unreverted.push((record.name, record.site));
        }
    }
    ReplaceError {
        message,
        replaced_targets: unreverted,
    }
}

fn target_addr(base: u64, rva: u64) -> Result<usize, String> {
    let address = base
        .checked_add(rva)
        .ok_or_else(|| format!("base=0x{base:x}+rva=0x{rva:x} 溢出"))?;
    usize::try_from(address).map_err(|_| format!("地址 0x{address:x} 超出 usize"))
}

fn parse_rva(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))?;
    u64::from_str_radix(&hex.replace('_', ""), 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seams::HookInstall;
    use dstjit_common::BuildId;
    use dstjit_sig::{Anchor, How, Symbol};
    use std::collections::BTreeMap;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    const MARKER: [u8; 5] = [0xE9, 0x01, 0x02, 0x03, 0x04];
    const ORIGINAL: [u8; 5] = [0x48, 0x8B, 0xC1, 0xC3, 0x90];

    #[test]
    fn full_rollback_restores_first_target() {
        let page = Page::new();
        let base = page.base as u64;
        let installer = TestInstaller::new();
        installer.fail_on(page.base + 0x20);
        let db = make_db(&[("lua_a", 0), ("lua_b", 0x20), ("lua_c", 0x40)]);

        let err = replace_apis(&db, base, &installer).expect_err("second install fails");
        assert!(err.replaced_targets.is_empty(), "{err:?}");
        assert_eq!(
            page.read(page.base, 5),
            ORIGINAL,
            "first target not restored"
        );
        assert_eq!(
            page.read(page.base + 0x20, 5),
            ORIGINAL,
            "failed target changed"
        );
    }

    #[test]
    fn anchor_installed_once_and_trampoline_cached() {
        let page = Page::new();
        let base = page.base as u64;
        let installer = TestInstaller::new();
        let db = make_anchor_db(&[("lua_newstate", 0), ("lua_other", 0x20)]);

        let first = replace_apis(&db, base, &installer).expect("first replace");
        let second = replace_apis(&db, base, &installer).expect("second replace");

        assert_eq!(first.anchor, Some(page.base));
        assert_eq!(second.anchor, Some(page.base));
        assert_eq!(first.native_new_state, Some(page.base + 5));
        assert_eq!(second.native_new_state, first.native_new_state);
        assert_eq!(installer.install_count(page.base), 1, "anchor reinstalled");
        assert_eq!(page.read(page.base, 5), MARKER);
    }

    #[test]
    fn non_anchor_reverts_before_reinstall() {
        let page = Page::new();
        let base = page.base as u64;
        let installer = TestInstaller::new();
        let db = make_db(&[("lua_x", 0)]);

        let first = replace_apis(&db, base, &installer).expect("first replace");
        assert_eq!(first.replaced, vec![("lua_x".into(), page.base)]);
        let second = replace_apis(&db, base, &installer).expect("second replace");
        assert_eq!(second.replaced, vec![("lua_x".into(), page.base)]);

        assert_eq!(installer.revert_target_count(page.base), 1);
        assert_eq!(installer.install_count(page.base), 2);
        assert_eq!(page.read(page.base, 5), MARKER, "patch not single-layer");
    }

    #[test]
    fn internal_symbols_are_skipped() {
        let page = Page::new();
        let installer = TestInstaller::new();
        let mut db = make_db(&[("lua_visible", 0)]);
        db.symbols.insert(
            "lua_internal".into(),
            Symbol {
                offset: 0x20,
                rva: "0x20".into(),
                pattern: "90 90".into(),
                pattern_offset: 0,
                how: How::Internal,
            },
        );
        let outcome = replace_apis(&db, page.base as u64, &installer).expect("replace");
        assert_eq!(outcome.replaced, vec![("lua_visible".into(), page.base)]);
        assert_eq!(installer.install_count(page.base + 0x20), 0);
    }

    #[test]
    fn plan_apis_reports_rva_addresses() {
        let db = make_db(&[("lua_a", 0), ("lua_b", 0x20)]);
        let plan = plan_apis(&db, 0x1000).expect("plan");
        assert_eq!(
            plan,
            vec![("lua_a".into(), 0x1000), ("lua_b".into(), 0x1020)]
        );
    }

    #[test]
    fn plan_fixture_20_matches_json_rva() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/signatures_server_20.v2.json");
        let db = SignatureDb::load(&path).expect("load fixture");
        let base = 0x41fe50u64;
        let plan = plan_apis(&db, base).expect("plan");
        assert_eq!(plan.len(), 20);
        for (name, site) in &plan {
            let symbol = db.symbols.get(name).expect("symbol");
            let rva = parse_rva(&symbol.rva).expect("rva");
            assert_eq!(*site as u64, base + rva, "{name}");
        }
        assert_eq!(
            plan.iter()
                .find(|(name, _)| name == "lua_newstate")
                .map(|(_, site)| *site),
            Some(0x429a50)
        );
    }

    fn make_db(symbols: &[(&str, u64)]) -> SignatureDb {
        make_db_with_anchor(symbols, 0x10000)
    }

    fn make_anchor_db(symbols: &[(&str, u64)]) -> SignatureDb {
        make_db_with_anchor(symbols, 0)
    }

    fn make_db_with_anchor(symbols: &[(&str, u64)], anchor_rva: u64) -> SignatureDb {
        let mut map = BTreeMap::new();
        for (name, rva) in symbols {
            map.insert(
                (*name).to_string(),
                Symbol {
                    offset: *rva as i64 - anchor_rva as i64,
                    rva: format!("0x{rva:x}"),
                    pattern: "90 90".into(),
                    pattern_offset: 0,
                    how: How::Pattern,
                },
            );
        }
        SignatureDb {
            format_version: dstjit_sig::FORMAT_VERSION,
            definition_revision: dstjit_sig::DEFINITION_REVISION,
            platform: "linux-x64".into(),
            role: "server".into(),
            build_id: BuildId::default(),
            anchor: Anchor {
                name: "lua_newstate".into(),
                rva: format!("0x{anchor_rva:x}"),
                pattern: "90 90".into(),
            },
            backup_anchor: Anchor {
                name: "lua_pcall".into(),
                rva: format!("0x{:x}", anchor_rva + 0x100),
                pattern: "90 90".into(),
            },
            anchor_distance: 0x100,
            symbols: map,
            hotfixes: BTreeMap::new(),
            engine_slots: BTreeMap::new(),
        }
    }

    struct Page {
        base: usize,
        len: usize,
    }

    impl Page {
        fn new() -> Self {
            let len = 4096;
            let p = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            assert_ne!(
                p,
                libc::MAP_FAILED,
                "mmap: {}",
                std::io::Error::last_os_error()
            );
            let base = p as usize;
            for offset in [0usize, 0x20, 0x40] {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        ORIGINAL.as_ptr(),
                        (base + offset) as *mut u8,
                        ORIGINAL.len(),
                    );
                }
            }
            Self { base, len }
        }

        fn read(&self, addr: usize, len: usize) -> [u8; 5] {
            let mut out = [0u8; 5];
            assert_eq!(len, 5);
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, out.as_mut_ptr(), 5);
            }
            out
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            unsafe {
                libc::munmap(self.base as *mut libc::c_void, self.len);
            }
        }
    }

    struct Entry {
        target: usize,
        original: [u8; 5],
        trampoline: usize,
    }

    struct TestInstaller {
        next: AtomicU64,
        fail_on: Mutex<Option<usize>>,
        entries: Mutex<HashMap<u64, Entry>>,
        by_target: Mutex<HashMap<usize, u64>>,
        install_calls: Mutex<Vec<usize>>,
        revert_target_calls: Mutex<Vec<usize>>,
    }

    impl TestInstaller {
        fn new() -> Self {
            Self {
                next: AtomicU64::new(1),
                fail_on: Mutex::new(None),
                entries: Mutex::new(HashMap::new()),
                by_target: Mutex::new(HashMap::new()),
                install_calls: Mutex::new(Vec::new()),
                revert_target_calls: Mutex::new(Vec::new()),
            }
        }

        fn fail_on(&self, target: usize) {
            *self.fail_on.lock().unwrap() = Some(target);
        }

        fn install_count(&self, target: usize) -> usize {
            self.install_calls
                .lock()
                .unwrap()
                .iter()
                .filter(|t| **t == target)
                .count()
        }

        fn revert_target_count(&self, target: usize) -> usize {
            self.revert_target_calls
                .lock()
                .unwrap()
                .iter()
                .filter(|t| **t == target)
                .count()
        }

        fn read(target: usize) -> [u8; 5] {
            let mut out = [0u8; 5];
            unsafe {
                std::ptr::copy_nonoverlapping(target as *const u8, out.as_mut_ptr(), 5);
            }
            out
        }

        fn write(target: usize, bytes: &[u8; 5]) {
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, 5);
            }
        }
    }

    impl HookInstaller for TestInstaller {
        fn install(&self, target: usize, _replacement: usize) -> Result<HookInstall, Error> {
            self.install_calls.lock().unwrap().push(target);
            if *self.fail_on.lock().unwrap() == Some(target) {
                return Err(Error::Unsupported(format!("test failure at 0x{target:x}")));
            }
            let mut by_target = self.by_target.lock().unwrap();
            if by_target.contains_key(&target) {
                return Err(Error::Unsupported(format!(
                    "double install target 0x{target:x}"
                )));
            }
            let original = Self::read(target);
            if original == MARKER {
                return Err(Error::Unsupported(format!(
                    "target 0x{target:x} already patched"
                )));
            }
            Self::write(target, &MARKER);
            let token = self.next.fetch_add(1, Ordering::Relaxed);
            by_target.insert(target, token);
            self.entries.lock().unwrap().insert(
                token,
                Entry {
                    target,
                    original,
                    trampoline: target + 5,
                },
            );
            Ok(HookInstall {
                handle: HookHandle::new(token),
                trampoline: target + 5,
            })
        }

        fn revert(&self, h: HookHandle) -> Result<(), Error> {
            let entry = self
                .entries
                .lock()
                .unwrap()
                .remove(&h.token())
                .ok_or_else(|| Error::Unsupported("unknown hook token".into()))?;
            self.by_target.lock().unwrap().remove(&entry.target);
            Self::write(entry.target, &entry.original);
            Ok(())
        }

        fn installed_trampoline(&self, target: usize) -> Option<usize> {
            let by_target = self.by_target.lock().unwrap();
            let token = by_target.get(&target)?;
            self.entries
                .lock()
                .unwrap()
                .get(token)
                .map(|entry| entry.trampoline)
        }

        fn revert_target(&self, target: usize) -> Result<(), Error> {
            self.revert_target_calls.lock().unwrap().push(target);
            let token = self
                .by_target
                .lock()
                .unwrap()
                .remove(&target)
                .ok_or_else(|| Error::Unsupported(format!("target 0x{target:x} not installed")))?;
            let entry = self
                .entries
                .lock()
                .unwrap()
                .remove(&token)
                .ok_or_else(|| Error::Unsupported("unknown hook token".into()))?;
            Self::write(entry.target, &entry.original);
            Ok(())
        }
    }
}
