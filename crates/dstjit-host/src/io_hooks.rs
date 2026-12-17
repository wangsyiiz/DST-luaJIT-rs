//! 10c S3：`require` / `kleiloadlua` 的 C 函数体入口钩子（v1 只做 relocation）。
//!
//! 两条钩子共用同一替换策略：读第 1 参 → 查一层重定向表 → `pushstring` +
//! `replace` 改写 → 经 trampoline 调原生。装钩失败只返回 `Err`，由调用方
//! WARN，绝不并入 `ReplaceApis` 的全量回滚。

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use dstjit_compat::io_redirect::{
    LUA_TFUNCTION, LUAJIT_MODE_OFF_ALLFUNC, LuaModGuardApi, LuaRedirectApi, RelocationTable,
    effective_first_arg_name, redirect_first_arg,
};
use dstjit_compat::modguard::EncryptedMods;

/// 加密模组判定 + 加载后 PROTO_NOJIT。
struct ModGuard {
    api: LuaModGuardApi,
    mods: EncryptedMods,
    logged: Mutex<HashSet<String>>,
}

impl ModGuard {
    fn should_nojit(&self, filename: &str) -> bool {
        if !self.mods.is_encrypted_filename(filename) {
            return false;
        }
        if std::env::var_os("DSTJIT_LOG_PATH").is_some()
            && let Some((name, _)) = dstjit_compat::modguard::mod_parts(filename)
        {
            let mut logged = self.logged.lock().unwrap_or_else(|e| e.into_inner());
            if logged.insert(name.clone()) {
                crate::logging::append_line(
                    "INFO",
                    &format!("modguard: encrypted mod={name} -> PROTO_NOJIT"),
                );
            }
        }
        true
    }
}

/// 两条钩子共享的上下文（API 指针 + 重定向表 + 各自的 trampoline）。
pub struct IoHookContext {
    api: LuaRedirectApi,
    relocations: RwLock<Arc<RelocationTable>>,
    require_trampoline: AtomicUsize,
    kleiloadlua_trampoline: AtomicUsize,
    mod_guard: OnceLock<ModGuard>,
}

impl IoHookContext {
    pub fn new(api: LuaRedirectApi, relocations: RelocationTable) -> Self {
        Self {
            api,
            relocations: RwLock::new(Arc::new(relocations)),
            require_trampoline: AtomicUsize::new(0),
            kleiloadlua_trampoline: AtomicUsize::new(0),
            mod_guard: OnceLock::new(),
        }
    }

    /// 启用加密模组 `PROTO_NOJIT` 策略（启动时一次）。
    pub fn enable_mod_guard(&self, api: LuaModGuardApi) -> bool {
        self.set_mod_guard(ModGuard {
            api,
            mods: EncryptedMods::new(),
            logged: Mutex::new(HashSet::new()),
        })
    }

    /// 测试用：模组路径以 `base` 为基准解析（生产用 cwd）。
    pub fn enable_mod_guard_with_base(
        &self,
        api: LuaModGuardApi,
        base: std::path::PathBuf,
    ) -> bool {
        self.set_mod_guard(ModGuard {
            api,
            mods: EncryptedMods::with_base(base),
            logged: Mutex::new(HashSet::new()),
        })
    }

    fn set_mod_guard(&self, guard: ModGuard) -> bool {
        self.mod_guard.set(guard).is_ok()
    }

    /// 运行期替换重定向表（启动时一次；测试里用于切换场景）。
    pub fn set_relocations(&self, table: RelocationTable) {
        *self.relocations.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(table);
    }

    pub fn relocations_len(&self) -> usize {
        self.relocations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    fn table(&self) -> Arc<RelocationTable> {
        self.relocations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn mod_guard(&self) -> Option<&ModGuard> {
        self.mod_guard.get()
    }
}

static CONTEXT: OnceLock<&'static IoHookContext> = OnceLock::new();

/// 装钩目标（模块基址 + RVA 后的运行期地址）。
#[derive(Debug, Clone, Copy)]
pub struct InstallTargets {
    pub require: Option<usize>,
    pub kleiloadlua: Option<usize>,
}

/// 装钩结果：两条各自独立成败（与 ReplaceApis 的全量回滚分开计）。
#[derive(Debug, Clone)]
pub struct InstallReport {
    pub require: Option<Result<usize, String>>,
    pub kleiloadlua: Option<Result<usize, String>>,
    pub relocations: usize,
}

/// 安装 `require`（必选）与 `kleiloadlua`（可选）两条钩子。
///
/// 首次调用固定全局上下文；之后重复调用沿用同一上下文（trampoline 已在
/// 首次安装时写入）。任何一条失败只影响该条。
pub fn install(ctx: &'static IoHookContext, targets: InstallTargets) -> InstallReport {
    let ctx = *CONTEXT.get_or_init(|| ctx);
    let require = targets
        .require
        .map(|target| install_one(ctx, target, require_replacement as *const () as usize, true));
    let kleiloadlua = targets.kleiloadlua.map(|target| {
        install_one(
            ctx,
            target,
            kleiloadlua_replacement as *const () as usize,
            false,
        )
    });
    InstallReport {
        require,
        kleiloadlua,
        relocations: ctx.relocations_len(),
    }
}

fn install_one(
    ctx: &IoHookContext,
    target: usize,
    replacement: usize,
    is_require: bool,
) -> Result<usize, String> {
    let installed =
        dstjit_hook::install(target, replacement).map_err(|e| format!("0x{target:x}: {e}"))?;
    let trampoline = installed.trampoline;
    // 钩子活到进程结束：保留 trampoline 页与 relay 槽。
    std::mem::forget(installed);
    if is_require {
        ctx.require_trampoline.store(trampoline, Ordering::Release);
    } else {
        ctx.kleiloadlua_trampoline
            .store(trampoline, Ordering::Release);
    }
    Ok(trampoline)
}

/// `require` 的 C 函数体替换。
///
/// # Safety
/// 由 5 字节钩子调用，`l` 是当前 `lua_State*`。
pub unsafe extern "C" fn require_replacement(l: *mut core::ffi::c_void) -> i32 {
    unsafe { redirect(l, true) }
}

/// `kleiloadlua` 的 C 函数体替换：先按重定向表改写第 1 参，调原函数；
/// 若返回的是加密模组的 chunk，再对该函数关 JIT（`PROTO_NOJIT`）。
///
/// # Safety
/// 由 5 字节钩子调用，`l` 是当前 `lua_State*`。
pub unsafe extern "C" fn kleiloadlua_replacement(l: *mut core::ffi::c_void) -> i32 {
    unsafe { redirect(l, false) }
}

unsafe fn redirect(l: *mut core::ffi::c_void, is_require: bool) -> i32 {
    let Some(ctx) = CONTEXT.get().copied() else {
        return 0;
    };
    let trampoline = if is_require {
        &ctx.require_trampoline
    } else {
        &ctx.kleiloadlua_trampoline
    };
    // 极短竞态：钩子已写入、trampoline 尚未 store 时，自旋等它。
    let mut addr = trampoline.load(Ordering::Acquire);
    let mut spins = 0u32;
    while addr == 0 {
        std::hint::spin_loop();
        addr = trampoline.load(Ordering::Acquire);
        spins += 1;
        if spins > 50_000_000 {
            return 0;
        }
    }
    let table = ctx.table();
    if is_require {
        return unsafe { redirect_first_arg(l, &ctx.api, &table, addr) };
    }

    let filename = unsafe { effective_first_arg_name(l, &ctx.api, &table) };
    let f: unsafe extern "C" fn(*mut core::ffi::c_void) -> i32 =
        unsafe { std::mem::transmute(addr) };
    let nres = unsafe { f(l) };
    if nres >= 1
        && let (Some(guard), Some(filename)) = (ctx.mod_guard(), filename.as_deref())
        && guard.should_nojit(filename)
    {
        let idx = -nres;
        if unsafe { (guard.api.lua_type)(l, idx) } == LUA_TFUNCTION {
            unsafe {
                (guard.api.lua_jit_setmode)(l, idx, LUAJIT_MODE_OFF_ALLFUNC);
            }
        }
    }
    nres
}
