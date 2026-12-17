//! #11：把 `dstjit-vm` 的 JIT 选择 / API 接管真正接进注入链。
//!
//! 顺序：
//! 1. 解析 `/proc/self/maps` 得到主 exe 的加载基址；
//! 2. 用冻结签名库里的 anchor 在内存里做一次 sanity check；
//! 3. `dstjit_vm::init` → dlopen LuaJIT（P1a 补丁版）；
//! 4. 过滤签名单：只替换 `lua_newstate` / LuaJIT 真有的 API；
//! 5. 用 5 字节 FastHook 把游戏 Lua 模块的 API 入口接到 LuaJIT；
//!    anchor=`CreateStateForCurrentVm`，close=`CloseStateForCurrentVm`。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use dstjit_common::{Error, GameLuaType, HookError};
use dstjit_sig::SignatureDb;
use dstjit_vm::seams::{HookHandle, HookInstall, HookInstaller, LuaApiTable};

static HOOKS: OnceLock<HookAdapter> = OnceLock::new();

/// 最近一次成功解析的主模块基址（崩溃调试用）。
pub static MODULE_BASE: AtomicUsize = AtomicUsize::new(0);

pub struct JitWire {
    pub installed: usize,
    pub skipped: usize,
    pub skipped_names: Vec<String>,
    pub hotfix_installed: usize,
    pub hotfix_names: Vec<String>,
    pub fingerprint: usize,
    pub symbols: usize,
    pub lib_path: PathBuf,
    pub module_base: u64,
}

/// 打开 mode=jit：失败时调用方按 game 继续（这里会先 `force_game`）。
pub fn enable_jit(db_path: &Path) -> Result<JitWire, String> {
    let mut db = SignatureDb::load_frozen(db_path).map_err(|e| format!("load signatures: {e}"))?;
    let exe = exe_path().ok_or_else(|| "cannot resolve /proc/self/exe".to_string())?;
    let base = module_base(&exe).ok_or_else(|| {
        format!(
            "cannot find module base for {} in /proc/self/maps",
            exe.display()
        )
    })?;
    MODULE_BASE.store(base as usize, Ordering::Release);
    sanity_check_anchor(&db, &exe, base)?;

    // hotfix 必须在装任何 API 钩之前完成"识别"：pattern 缺失、landmark
    // 不成立都直接 Err，调用方保持 game，绝不半装。
    let located = dstjit_sig::locate_hotfixes(&db, base, &exe)
        .map_err(|e| format!("locate hotfixes: {e}"))?;
    for hotfix in &located {
        let landmarks = hotfix
            .landmarks
            .as_ref()
            .map(|l| {
                format!(
                    " debug@0x{:x} getsize@0x{:x} globals+0x{:x} pushcclosure+0x{:x} setfield+0x{:x}",
                    l.debug_string_rva,
                    l.getsize_string_rva,
                    l.globals_index_offset,
                    l.pushcclosure_call_offset,
                    l.setfield_call_offset
                )
            })
            .unwrap_or_default();
        crate::logging::append_line(
            "INFO",
            &format!(
                "hotfix: located name={} rva=0x{:x} stored_rva=0x{:x} site=0x{:x}{landmarks}",
                hotfix.name, hotfix.rva, hotfix.stored_rva, hotfix.site
            ),
        );
    }

    // core.vm.execution_error：只解码引擎的两个数据槽；失败只 warn，
    // 不阻止 mode=jit（写穿保持关闭，绝不猜地址）。
    let exec_error = match dstjit_sig::locate_execution_error(&db, base, &exe) {
        Ok(Some(located_err)) => {
            let flag_va = base.saturating_add(located_err.storage.flag);
            let buffer_va = base.saturating_add(located_err.storage.buffer);
            crate::logging::append_line(
                "INFO",
                &format!(
                    "execution-error: located helper=0x{:x} flag=0x{:x} buffer=0x{:x}",
                    located_err.site, flag_va, buffer_va
                ),
            );
            Some(located_err)
        }
        Ok(None) => {
            crate::logging::append_line(
                "WARN",
                "execution-error: signature core.vm.execution_error absent; write-through disabled",
            );
            None
        }
        Err(e) => {
            crate::logging::append_line(
                "WARN",
                &format!("execution-error: signature not resolved ({e}); write-through disabled"),
            );
            None
        }
    };

    let api_names: Vec<String> = db
        .symbols
        .keys()
        .filter(|name| dstjit_vm::is_lua_api_name(name))
        .cloned()
        .collect();
    let lib_path = luajit_path();
    if std::env::var_os("DSTJIT_DISABLE_PUC_DUMP").is_some() {
        crate::logging::append_line(
            "INFO",
            "vm: puc dump bridge disabled by DSTJIT_DISABLE_PUC_DUMP",
        );
    }
    let outcome = dstjit_vm::init(dstjit_vm::VmConfig::from_common(
        GameLuaType::Jit,
        false,
        lib_path.clone(),
        api_names,
    ));
    if outcome.kind != dstjit_vm::VmKind::Jit {
        return Err(outcome
            .fallback
            .unwrap_or_else(|| "jit init selected game".into()));
    }

    if let Some(exec_error) = exec_error {
        let flag = usize::try_from(base.saturating_add(exec_error.storage.flag));
        let buffer = usize::try_from(base.saturating_add(exec_error.storage.buffer));
        match (flag, buffer) {
            (Ok(flag), Ok(buffer)) => {
                match dstjit_vm::publish_execution_error_storage(flag, buffer) {
                    Ok(dstjit_vm::ExecErrorSlotStatus::Published { flag, buffer }) => {
                        crate::logging::append_line(
                            "INFO",
                            &format!(
                                "execution-error: published to VM slots flag=0x{flag:x} buffer=0x{buffer:x}"
                            ),
                        );
                    }
                    Ok(dstjit_vm::ExecErrorSlotStatus::MissingExports) => {
                        crate::logging::append_line(
                            "WARN",
                            "execution-error: VM has no extern_error_message_buffer / \
                         extern_had_execution_error exports (stock LuaJIT); write-through disabled",
                        );
                    }
                    Err(e) => {
                        crate::logging::append_line(
                            "WARN",
                            &format!(
                                "execution-error: publish failed ({e}); write-through disabled"
                            ),
                        );
                    }
                }
            }
            _ => crate::logging::append_line(
                "WARN",
                "execution-error: engine slot VA 超出 usize; write-through disabled",
            ),
        }
    }

    let total = db.symbols.len();
    let mut skipped_names = Vec::new();
    db.symbols.retain(|name, _| {
        let keep = name == dstjit_vm::lua_api::VM_ANCHOR || dstjit_vm::resolve_api(name).is_some();
        if !keep {
            skipped_names.push(name.clone());
        }
        keep
    });
    let skipped = total - db.symbols.len();

    let installer = hooks();
    let table = VmTable;
    let replaced = match dstjit_vm::replace_apis_with_table(&db, base, installer, &table) {
        Ok(outcome) => outcome,
        Err(e) => {
            let reason = format!("replace_apis: {e}");
            dstjit_vm::force_game(reason.clone());
            return Err(reason);
        }
    };
    if replaced.replaced.is_empty() {
        dstjit_vm::force_game("replace_apis installed zero hooks");
        return Err("replace_apis installed zero hooks".into());
    }

    if let Some(native_new_state) = replaced.native_new_state {
        let f: dstjit_vm::anchor::LuaNewStateFn = unsafe { std::mem::transmute(native_new_state) };
        dstjit_vm::anchor::set_native_new_state(f);
    }
    if let Some(site) = symbol_site(&db, base, "lua_close")
        && let Some(trampoline) = installer.installed_trampoline(site)
    {
        dstjit_vm::set_native_lua_close(trampoline);
    }

    let mut hotfix_installed = 0usize;
    let mut hotfix_names = Vec::new();
    if !located.is_empty() {
        if let Err(e) = dstjit_vm::prime_hotfix_api() {
            degrade_to_game(installer, &replaced, format!("hotfix API prime: {e}"));
            return Err(format!("hotfix API prime: {e}"));
        }
        match dstjit_vm::install_hotfixes(&located, installer) {
            Ok(outcome) => {
                hotfix_names = outcome
                    .installed
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect();
                hotfix_installed = outcome.installed.len();
            }
            Err(e) => {
                let reason = format!("install hotfixes: {e}");
                degrade_to_game(installer, &replaced, reason.clone());
                return Err(reason);
            }
        }
    }

    Ok(JitWire {
        installed: replaced.replaced.len(),
        skipped,
        skipped_names,
        hotfix_installed,
        hotfix_names,
        fingerprint: outcome.fingerprint.unwrap_or(0),
        symbols: outcome.jit_symbols,
        lib_path,
        module_base: base,
    })
}

/// hotfix 失败时降级：撤销所有非 anchor API 钩（anchor 留给
/// `CreateStateForCurrentVm` 的 game 分支），清掉 `lua_close` trampoline
/// 缓存，然后强制回 game。这样 PUC state 不会拿到 LuaJIT 的 API 入口。
fn degrade_to_game(installer: &HookAdapter, replaced: &dstjit_vm::ReplaceOutcome, reason: String) {
    let mut failed = Vec::new();
    for (name, site) in &replaced.replaced {
        if Some(*site) == replaced.anchor {
            continue;
        }
        if installer.revert_target(*site).is_err() {
            failed.push(name.clone());
        }
    }
    dstjit_vm::set_native_lua_close(0);
    dstjit_vm::force_game(reason.clone());
    crate::logging::append_line(
        "ERROR",
        &format!(
            "hotfix: {reason}; degraded to game (reverted api hooks={}{})",
            replaced.replaced.len().saturating_sub(1),
            if failed.is_empty() {
                String::new()
            } else {
                format!(" unreverted={}", failed.join(","))
            }
        ),
    );
}

fn hooks() -> &'static HookAdapter {
    HOOKS.get_or_init(HookAdapter::default)
}

/// 宿主侧 `HookInstaller`：把 `dstjit_hook::Installed` 留在静态表里，
/// 让钩子活到进程结束（本单不做热切换/卸载）。
#[derive(Default)]
struct HookAdapter {
    installed: Mutex<HashMap<usize, dstjit_hook::Installed>>,
}

impl HookAdapter {
    fn lock_installed(&self) -> std::sync::MutexGuard<'_, HashMap<usize, dstjit_hook::Installed>> {
        match self.installed.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn take(&self, target: usize) -> Option<dstjit_hook::Installed> {
        self.lock_installed().remove(&target)
    }
}

impl HookInstaller for HookAdapter {
    fn install(&self, target: usize, replacement: usize) -> Result<HookInstall, Error> {
        let inst = dstjit_hook::install(target, replacement)
            .map_err(|e| Error::Hook(HookError::Patch(format!("0x{target:x}: {e}"))))?;
        let trampoline = inst.trampoline;
        let mut map = self.lock_installed();
        if let Some(old) = map.remove(&target) {
            let _ = dstjit_hook::uninstall(&old);
        }
        map.insert(target, inst);
        Ok(HookInstall {
            handle: HookHandle::new(target as u64),
            trampoline,
        })
    }

    fn revert(&self, h: HookHandle) -> Result<(), Error> {
        self.revert_target(h.token() as usize)
    }

    fn installed_trampoline(&self, target: usize) -> Option<usize> {
        self.lock_installed()
            .get(&target)
            .map(|inst| inst.trampoline)
    }

    fn revert_target(&self, target: usize) -> Result<(), Error> {
        if let Some(inst) = self.take(target) {
            dstjit_hook::uninstall(&inst)
                .map_err(|e| Error::Hook(HookError::Patch(format!("0x{target:x}: {e}"))))?;
        }
        Ok(())
    }
}

/// 名字 → 运行期地址。只有 anchor / close 两个不来自 LuaJIT 导出表。
struct VmTable;

impl LuaApiTable for VmTable {
    fn resolve(&self, name: &str) -> Option<usize> {
        match name {
            dstjit_vm::lua_api::VM_ANCHOR => {
                Some(dstjit_vm::CreateStateForCurrentVm as *const () as usize)
            }
            "lua_close" => Some(dstjit_vm::CloseStateForCurrentVm as *const () as usize),
            // 引擎在 lua_newstate 之后会再调一次 luaL_openlibs，可能把 jit 重新注册回来。
            "luaL_openlibs" => Some(dstjit_vm::OpenLibsForCurrentVm as *const () as usize),
            _ => dstjit_vm::resolve_api(name),
        }
    }
}

fn exe_path() -> Option<PathBuf> {
    std::fs::read_link("/proc/self/exe")
        .or_else(|_| std::env::current_exe())
        .ok()
}

pub(crate) fn module_base(exe: &Path) -> Option<u64> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    parse_maps_base(&maps, exe)
}

/// 从 `/proc/self/maps` 找 offset=0 的同一 exe 映射；其 start 即 PIE 加载基址。
pub(crate) fn parse_maps_base(maps: &str, exe: &Path) -> Option<u64> {
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    for line in maps.lines() {
        let mut fields = line.split_whitespace();
        let range = fields.next()?;
        let _perms = fields.next()?;
        let offset = fields.next()?;
        let _dev = fields.next()?;
        let _inode = fields.next()?;
        let path: Vec<&str> = fields.collect();
        if path.is_empty() {
            continue;
        }
        let path = path.join(" ");
        let path = path.trim_end_matches(" (deleted)");
        let candidate = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
        if candidate != exe {
            continue;
        }
        let offset = u64::from_str_radix(offset, 16).ok()?;
        if offset != 0 {
            continue;
        }
        let start = range.split('-').next()?;
        return u64::from_str_radix(start, 16).ok();
    }
    None
}

fn sanity_check_anchor(db: &SignatureDb, exe: &Path, base: u64) -> Result<(), String> {
    let bytes = std::fs::read(exe).map_err(|e| format!("read {}: {e}", exe.display()))?;
    let rva = parse_hex(&db.anchor.rva).ok_or_else(|| "invalid anchor rva".to_string())?;
    let start = usize::try_from(rva).map_err(|_| "anchor rva too large".to_string())?;
    let end = start
        .checked_add(8)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "anchor rva outside exe".to_string())?;
    let addr = base
        .checked_add(rva)
        .ok_or_else(|| "base+rva overflow".to_string())?;
    let live = unsafe { std::slice::from_raw_parts(addr as usize as *const u8, 8) };
    if live != &bytes[start..end] {
        return Err(format!(
            "anchor bytes mismatch at base=0x{base:x}+rva=0x{rva:x}"
        ));
    }
    Ok(())
}

fn symbol_site(db: &SignatureDb, base: u64, name: &str) -> Option<usize> {
    let rva = db.symbols.get(name).and_then(|s| parse_hex(&s.rva))?;
    usize::try_from(base.checked_add(rva)?).ok()
}

fn parse_hex(text: &str) -> Option<u64> {
    let t = text.trim();
    let h = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"))?;
    u64::from_str_radix(&h.replace('_', ""), 16).ok()
}

fn luajit_path() -> PathBuf {
    if let Some(path) = std::env::var_os("DSTJIT_LUAJIT_LIB") {
        return PathBuf::from(path);
    }
    if let Some(exe) = exe_path()
        && let Some(dir) = exe.parent()
    {
        for candidate in [
            dir.join("libluajit-p3.so"),
            dir.join("lib64/libluajit-p3.so"),
        ] {
            if candidate.exists() {
                return candidate;
            }
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/libluajit-p1a.so")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_parser_finds_offset_zero_mapping() {
        let maps = "\
555555554000-555555555000 r--p 00000000 08:01 123 /tmp/exe\n\
555555555000-555555556000 r-xp 00001000 08:01 123 /tmp/exe\n\
7ffffffde000-7ffffffff000 rw-p 00000000 00:00 0 \n";
        assert_eq!(
            parse_maps_base(maps, Path::new("/tmp/exe")),
            Some(0x555555554000)
        );
    }

    #[test]
    fn maps_parser_handles_space_in_path() {
        let maps = "1000-2000 r--p 00000000 08:01 1 /tmp/a b/exe\n";
        assert_eq!(
            parse_maps_base(maps, Path::new("/tmp/a b/exe")),
            Some(0x1000)
        );
    }
}
