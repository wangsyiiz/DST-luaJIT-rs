//! 注入主链（#10）：配置 → 崩溃护栏 → 装 `chdir` 钩子 → 命中 `../data`
//! → 免费自检（build_id / 签名 / FDE / 双锚）→ 选 VM 模式 → 写 sentinel
//! → 调 trampoline 返回原 `chdir`。
//!
//! 本单 `mode=game`：不替换任何 Lua API、不 dlopen LuaJIT。`mode=jit`
//! 的 state_create 初始化留给 #11（代码里保留 TODO）。

use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use dstjit_common::GameLuaType;
use dstjit_compat::io_hijack::{RedirectOutcome, redirect_scripts_zip};
use dstjit_compat::io_redirect::{LuaModGuardApi, LuaRedirectApi, RelocationTable};

use crate::config::{self, Config};
use crate::crash::{Sentinel, SentinelState};
use crate::io_hooks::{self, InstallTargets, IoHookContext};
use crate::logging;

type ChdirFn = unsafe extern "C" fn(*const c_char) -> c_int;

static CONFIG: OnceLock<Config> = OnceLock::new();
static INSTALLED: OnceLock<dstjit_hook::Installed> = OnceLock::new();
static FUNC_RANGES: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static INJECTED: AtomicBool = AtomicBool::new(false);

/// 安装启动钩子。顺序写死：日志路径 → 配置 → sentinel 检查 → 装钩。
pub fn install_startup_hook() -> bool {
    if HOOK_INSTALLED.swap(true, Ordering::AcqRel) {
        return true;
    }

    install_crash_trace();
    // 先固定日志绝对路径（角色/文件名），后续 chdir 不影响。
    let _ = logging::log_path();
    let config = load_config();

    let sentinel = Sentinel::new(&config.sentinel_dir);
    if sentinel.state() == Some(SentinelState::Armed) {
        let _ = sentinel.write_skipped();
        logging::append_line(
            "ERROR",
            "crash: previous run did not exit cleanly, skipping inject",
        );
        // 只跳这一次；下一轮读到 skipped 会照常注入。
        HOOK_INSTALLED.store(false, Ordering::Release);
        return false;
    }

    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"chdir".as_ptr()) };
    if sym.is_null() {
        logging::append_line("ERROR", "hook: chdir not found");
        HOOK_INSTALLED.store(false, Ordering::Release);
        return false;
    }
    let target = sym as usize;

    match dstjit_hook::install(target, chdir_hook as *const () as usize) {
        Ok(installed) => {
            let _ = INSTALLED.set(installed);
            logging::append_line("INFO", &format!("hook: chdir installed at 0x{target:x}"));
            true
        }
        Err(e) => {
            logging::append_line("ERROR", &format!("hook: chdir install failed: {e}"));
            HOOK_INSTALLED.store(false, Ordering::Release);
            false
        }
    }
}

/// 调试用：`DSTJIT_CRASH_TRACE=1` 时把 SIGSEGV/SIGABRT 的 RIP/RSP 写到 stderr，
/// 方便在没有 gdb 的机器上定位“第一个被接管的 API 崩在哪”。
fn install_crash_trace() {
    if std::env::var_os("DSTJIT_CRASH_TRACE").is_none()
        && std::env::var_os("DSTJIT_ABI_SENTINEL").is_none()
    {
        return;
    }
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = crash_trace_handler as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigaction(libc::SIGSEGV, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGABRT, &sa, std::ptr::null_mut());
    }
}

unsafe extern "C" fn crash_trace_handler(sig: c_int, info: *mut libc::siginfo_t, ctx: *mut c_void) {
    #[cfg(target_arch = "x86_64")]
    {
        let uc = ctx as *mut libc::ucontext_t;
        let rip = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] } as usize;
        let rsp = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RSP as usize] } as usize;
        let rdi = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RDI as usize] } as usize;
        let rsi = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RSI as usize] } as usize;
        let rdx = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RDX as usize] } as usize;
        let rcx = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RCX as usize] } as usize;
        let r8 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R8 as usize] } as usize;
        let r9 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R9 as usize] } as usize;
        let rax = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RAX as usize] } as usize;
        let rbx = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RBX as usize] } as usize;
        let rbp = unsafe { (*uc).uc_mcontext.gregs[libc::REG_RBP as usize] } as usize;
        let r10 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R10 as usize] } as usize;
        let r11 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R11 as usize] } as usize;
        let r12 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R12 as usize] } as usize;
        let r13 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R13 as usize] } as usize;
        let r14 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R14 as usize] } as usize;
        let r15 = unsafe { (*uc).uc_mcontext.gregs[libc::REG_R15 as usize] } as usize;
        let addr = if info.is_null() {
            0
        } else {
            (unsafe { (*info).si_addr() }) as usize
        };
        let base = crate::vm_wire::MODULE_BASE.load(Ordering::Acquire);
        let rva = rip.checked_sub(base).map(|v| v as u64);
        let func_rva = rva.and_then(func_rva_of);
        let rva_text = rva
            .map(|v| format!("0x{v:x}"))
            .unwrap_or_else(|| "?".into());
        let func_text = func_rva
            .map(|v| format!("0x{v:x}"))
            .unwrap_or_else(|| "?".into());
        let mut msg = format!(
            "[dstjit] crash signal={sig} addr=0x{addr:x} rip=0x{rip:x} rsp=0x{rsp:x} \
             base=0x{base:x} rva={rva_text} func_rva={func_text}\n\
             [dstjit] regs rax=0x{rax:x} rbx=0x{rbx:x} rcx=0x{rcx:x} rdx=0x{rdx:x} \
             rsi=0x{rsi:x} rdi=0x{rdi:x} rbp=0x{rbp:x} r8=0x{r8:x} r9=0x{r9:x} \
             r10=0x{r10:x} r11=0x{r11:x} r12=0x{r12:x} r13=0x{r13:x} \
             r14=0x{r14:x} r15=0x{r15:x}\n"
        );
        let in_module = |addr: usize| base != 0 && addr >= base && addr < base + 0x80_0000;
        let mut sp = (rsp + 0xf) & !0xf;
        for i in 0..32 {
            let val = unsafe { *(sp as *const usize) };
            if in_module(val) {
                msg.push_str(&format!(
                    "[dstjit] stk[{i}] 0x{val:x} rva=0x{:x}\n",
                    val - base
                ));
            } else {
                msg.push_str(&format!("[dstjit] stk[{i}] 0x{val:x}\n"));
            }
            sp += 8;
        }
        unsafe {
            libc::write(2, msg.as_ptr().cast::<c_void>(), msg.len());
            let mut frames = [std::ptr::null_mut::<c_void>(); 32];
            let n = backtrace(frames.as_mut_ptr(), frames.len() as c_int);
            backtrace_symbols_fd(frames.as_ptr(), n, 2);
        }
    }
    unsafe { libc::_exit(128 + sig) };
}

/// 注入点缓存 FDE 函数表，崩溃 handler 里只做二分查找（无分配/加锁）。
fn cache_func_ranges(exe: &std::path::Path) {
    if FUNC_RANGES.get().is_some() {
        return;
    }
    if let Ok(ranges) = dstjit_sig::FuncRanges::parse_elf(exe) {
        let _ = FUNC_RANGES.set(ranges.ranges().to_vec());
    }
}

fn func_rva_of(rva: u64) -> Option<u64> {
    let ranges = FUNC_RANGES.get()?;
    let i = ranges.partition_point(|(start, _)| *start <= rva);
    if i == 0 {
        return None;
    }
    let (start, end) = ranges[i - 1];
    (rva < end).then_some(start)
}

unsafe extern "C" {
    fn backtrace(buffer: *mut *mut c_void, size: c_int) -> c_int;
    fn backtrace_symbols_fd(buffer: *const *mut c_void, size: c_int, fd: c_int);
}

fn load_config() -> &'static Config {
    CONFIG.get_or_init(|| {
        let loaded = config::load();
        if !loaded.errors.is_empty() {
            logging::append_line("ERROR", &format!("config: {}", loaded.errors.join("; ")));
        }
        logging::append_line("INFO", &loaded.config.effective_line());
        loaded.config
    })
}

/// 我们的 `chdir` 替换体：只在 `path == "../data"` 时做一次冒烟注入，
/// 然后无条件经 trampoline 调原函数。
unsafe extern "C" fn chdir_hook(path: *const c_char) -> c_int {
    let is_data = !path.is_null() && unsafe { CStr::from_ptr(path) }.to_bytes() == b"../data";
    if is_data {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(inject_once));
    }

    // 钩子已装上但 trampoline 尚未发布（安装窗口内的极短竞态）时，直接走 libc，
    // 绝不返回错误码——注入器任何情况下都不允许改变游戏行为。
    match INSTALLED.get() {
        Some(installed) => {
            let original: ChdirFn = unsafe { std::mem::transmute(installed.trampoline) };
            unsafe { original(path) }
        }
        None => unsafe { libc::chdir(path) },
    }
}

/// 注入动作：`AtomicBool` 保证只执行一次。
pub fn inject_once() -> bool {
    if INJECTED.swap(true, Ordering::AcqRel) {
        return false;
    }

    // 游戏启动早期会装自己的 crash handler；在注入点重新装我们的调试 trap。
    install_crash_trace();
    let config = load_config();
    let sentinel = Sentinel::new(&config.sentinel_dir);
    if sentinel.state() == Some(SentinelState::Armed) {
        let _ = sentinel.write_skipped();
        logging::append_line(
            "ERROR",
            "crash: previous run did not exit cleanly, skipping inject",
        );
        return false;
    }

    logging::append_line("INFO", "inject: triggered by ../data");
    let exe = exe_info();
    logging::append_line("INFO", &exe.line);
    cache_func_ranges(&exe.path);

    // 4. 免费能力自检：build_id + pattern 唯一 + FDE 入口 + 双锚距离。
    //    纯源码内联调用（不 fork/exec 子进程）。
    let check = self_check(&exe.path, config);
    // 4b. scripts.zip 同长度原地改写（可选；成功后签名校验仍以磁盘文件为准）。
    maybe_redirect_scripts_zip(&exe.path, config, check.ok);
    let mode = mode_for(config, check.ok);

    // 5/6. game 只写一行；jit 走 #11：dlopen LuaJIT → 装 API 钩。
    let mut jit_live = false;
    match mode {
        VmMode::Game => logging::append_line("INFO", "vm: mode=game (no api replacement)"),
        VmMode::Jit => {
            let signatures = config.signatures.as_deref();
            match signatures {
                Some(signatures) => match crate::vm_wire::enable_jit(signatures) {
                    Ok(wire) => {
                        jit_live = true;
                        logging::append_line(
                            "INFO",
                            &format!(
                                "vm: mode=jit lib={} symbols={} fingerprint=0x{:x}",
                                wire.lib_path.display(),
                                wire.symbols,
                                wire.fingerprint
                            ),
                        );
                        logging::append_line(
                            "INFO",
                            &format!("vm: module_base=0x{:x}", wire.module_base),
                        );
                        logging::append_line(
                            "INFO",
                            &format!("vm: installed={} skipped={}", wire.installed, wire.skipped),
                        );
                        if !wire.skipped_names.is_empty() {
                            logging::append_line(
                                "INFO",
                                &format!("vm: skipped names={}", wire.skipped_names.join(",")),
                            );
                        }
                        logging::append_line(
                            "INFO",
                            &format!(
                                "hotfix: installed={} names={}",
                                wire.hotfix_installed,
                                wire.hotfix_names.join(",")
                            ),
                        );
                    }
                    Err(e) => {
                        dstjit_vm::force_game(format!("jit wire failed: {e}"));
                        logging::append_line(
                            "ERROR",
                            &format!("vm: jit wire failed: {e}; falling back to game"),
                        );
                        logging::append_line("INFO", "vm: mode=game (no api replacement)");
                    }
                },
                None => logging::append_line(
                    "ERROR",
                    "vm: jit selected but no signatures path; falling back to game",
                ),
            }
        }
    }

    // 4c. 可选：host 侧每帧耗时打点（DSTJIT_TICK_PROBE=1，默认关闭）。
    crate::tick_probe::install_if_enabled(&exe.path, config, jit_live, check.ok);

    // 7. 可选层：require / kleiloadlua 文件名重定向钩子 + 加密模组 PROTO_NOJIT（失败只 WARN）。
    maybe_install_io_hooks(&exe.path, config, check.ok, jit_live);

    // 无论自检成败，启动钩子（chdir）都已经装上，所以照常写 armed；
    // 正常退出由 atexit 清掉（步骤 7），异常退出则下一轮只跳一次。
    let build_id = check.build_id;
    match sentinel.mark_alive(&exe.sha256, &build_id) {
        Ok(()) => logging::append_line(
            "INFO",
            &format!("sentinel: alive at {}", sentinel.path().display()),
        ),
        Err(e) => logging::append_line("ERROR", &format!("sentinel: create failed: {e}")),
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VmMode {
    Game,
    Jit,
}

/// 纯决策：自检失败一律 game；否则由配置决定（`disable_jit_when_server` 优先）。
fn mode_for(config: &Config, verify_ok: bool) -> VmMode {
    if !verify_ok || config.disable_jit_when_server || config.lua_vm_type == GameLuaType::Game {
        VmMode::Game
    } else {
        VmMode::Jit
    }
}

struct SelfCheck {
    ok: bool,
    build_id: String,
}

/// 调用 dstjit-sig 的离线自检；失败只记 ERROR，绝不阻止启动。
fn self_check(exe: &std::path::Path, config: &Config) -> SelfCheck {
    let Some(signatures) = config.signatures.as_deref() else {
        logging::append_line(
            "ERROR",
            "verify: build_id=unknown check=skipped reason=no signatures path",
        );
        return SelfCheck {
            ok: false,
            build_id: "unknown".into(),
        };
    };

    match dstjit_sig::verify_binary(exe, signatures) {
        Ok(report) => {
            let level = if report.ok() { "INFO" } else { "ERROR" };
            logging::append_line(level, &report.summary());
            SelfCheck {
                ok: report.ok(),
                build_id: report.build_id,
            }
        }
        Err(e) => {
            logging::append_line(
                "ERROR",
                &format!("verify: build_id=unknown check=FAILED reason={e}"),
            );
            SelfCheck {
                ok: false,
                build_id: "unknown".into(),
            }
        }
    }
}

/// 可选：把 `DEV=databundles/scripts.zip` 同长度原地改成 `script1.zip`。
/// 任何失败都只记 WARN，不改变启动流程。
fn maybe_redirect_scripts_zip(exe: &std::path::Path, config: &Config, verify_ok: bool) {
    if !config.disable_game_scripts_zip {
        return;
    }
    if !verify_ok {
        logging::append_line(
            "WARN",
            "io: scripts.zip rewrite skipped: signature self-check failed",
        );
        return;
    }
    let Some(signatures) = config.signatures.as_deref() else {
        logging::append_line(
            "WARN",
            "io: scripts.zip rewrite skipped: no signatures path",
        );
        return;
    };
    let db = match dstjit_sig::SignatureDb::load_frozen(signatures) {
        Ok(db) => db,
        Err(e) => {
            logging::append_line(
                "WARN",
                &format!("io: scripts.zip rewrite skipped: load signatures failed: {e}"),
            );
            return;
        }
    };
    let rva = match dstjit_sig::locate_scripts_zip_string(exe, &db) {
        Ok(rva) => rva,
        Err(e) => {
            logging::append_line(
                "WARN",
                &format!("io: scripts.zip rewrite skipped: locate failed: {e}"),
            );
            return;
        }
    };
    let Some(base) = crate::vm_wire::module_base(exe) else {
        logging::append_line(
            "WARN",
            "io: scripts.zip rewrite skipped: module base not found",
        );
        return;
    };
    let Some(addr) = base
        .checked_add(rva)
        .and_then(|addr| usize::try_from(addr).ok())
    else {
        logging::append_line("WARN", "io: scripts.zip rewrite skipped: address overflow");
        return;
    };
    let result = unsafe { redirect_scripts_zip(addr) };
    let (level, line) = redirect_log_line(&result, addr);
    logging::append_line(level, &line);
}

/// 纯分类：结果 → (日志级别, 日志行)。`Err`/`Skipped` 一律 WARN，不中止。
fn redirect_log_line(
    result: &Result<RedirectOutcome, String>,
    addr: usize,
) -> (&'static str, String) {
    match result {
        Ok(RedirectOutcome::Redirected) => (
            "INFO",
            format!("io: scripts.zip redirected at 0x{addr:x} (DEV=databundles/script1.zip)"),
        ),
        Ok(RedirectOutcome::Skipped(reason)) => {
            ("WARN", format!("io: scripts.zip rewrite skipped: {reason}"))
        }
        Err(e) => ("WARN", format!("io: scripts.zip rewrite failed: {e}")),
    }
}

/// S3：配置了 `relocations` 时，钩 `require`/`kleiloadlua` 的 C 函数体入口；
/// JIT 模式下还会在 `kleiloadlua` 返回后给加密模组 chunk 关 JIT。
fn maybe_install_io_hooks(exe: &std::path::Path, config: &Config, verify_ok: bool, jit_live: bool) {
    let need_relocations = !config.relocations.is_empty();
    let guard_api = if jit_live {
        resolve_mod_guard_api()
    } else {
        None
    };
    let need_mod_guard = guard_api.is_some();
    if !need_relocations && !need_mod_guard {
        return;
    }
    if !verify_ok {
        logging::append_line(
            "WARN",
            "io: require/kleiloadlua hook skipped: signature self-check failed",
        );
        return;
    }
    let Some(signatures) = config.signatures.as_deref() else {
        logging::append_line(
            "WARN",
            "io: require/kleiloadlua hook skipped: no signatures path",
        );
        return;
    };
    let db = match dstjit_sig::SignatureDb::load_frozen(signatures) {
        Ok(db) => db,
        Err(e) => {
            logging::append_line(
                "WARN",
                &format!("io: require/kleiloadlua hook skipped: load signatures failed: {e}"),
            );
            return;
        }
    };
    let Some(base) = crate::vm_wire::module_base(exe) else {
        logging::append_line(
            "WARN",
            "io: require/kleiloadlua hook skipped: module base not found",
        );
        return;
    };
    let Some(api) = resolve_redirect_api(base, &db) else {
        logging::append_line(
            "WARN",
            "io: require/kleiloadlua hook skipped: Lua API symbols missing",
        );
        return;
    };
    let require_target = if need_relocations {
        match dstjit_sig::locate_hotfix_entry(exe, &db, dstjit_sig::REQUIRE_CFUNC)
            .ok()
            .and_then(|rva| base.checked_add(rva))
            .and_then(|addr| usize::try_from(addr).ok())
        {
            Some(target) => Some(target),
            None => {
                logging::append_line("WARN", "io: require hook skipped: locate failed");
                None
            }
        }
    } else {
        None
    };
    let kleiloadlua_target =
        match dstjit_sig::locate_hotfix_entry(exe, &db, dstjit_sig::KLEILOADLUA_CFUNC) {
            Ok(rva) => base
                .checked_add(rva)
                .and_then(|addr| usize::try_from(addr).ok()),
            Err(e) => {
                logging::append_line(
                    "WARN",
                    &format!("io: kleiloadlua hook skipped: locate failed: {e}"),
                );
                None
            }
        };

    let table = RelocationTable::from_pairs(
        config
            .relocations
            .iter()
            .map(|(from, to)| (from.clone(), to.clone())),
    );
    let ctx: &'static IoHookContext = Box::leak(Box::new(IoHookContext::new(api, table)));
    if let Some(guard_api) = guard_api {
        ctx.enable_mod_guard(guard_api);
        logging::append_line("INFO", "modguard: encrypted-mod PROTO_NOJIT enabled");
    }
    let report = io_hooks::install(
        ctx,
        InstallTargets {
            require: require_target,
            kleiloadlua: kleiloadlua_target,
        },
    );

    if let (Some(require_target), Some(result)) = (require_target, report.require) {
        match result {
            Ok(_) => logging::append_line(
                "INFO",
                &format!(
                    "io: require hooked at 0x{require_target:x} relocations={}",
                    report.relocations
                ),
            ),
            Err(e) => logging::append_line("WARN", &format!("io: require hook failed: {e}")),
        }
    }
    if let (Some(_target), Some(result)) = (kleiloadlua_target, report.kleiloadlua) {
        match result {
            Ok(_) => {
                logging::append_line("INFO", &format!("io: kleiloadlua hooked at 0x{_target:x}"))
            }
            Err(e) => logging::append_line("WARN", &format!("io: kleiloadlua hook failed: {e}")),
        }
    }
}

/// 从签名库解析重定向替换体需要的三个 Lua API（base + RVA）。
fn resolve_redirect_api(base: u64, db: &dstjit_sig::SignatureDb) -> Option<LuaRedirectApi> {
    fn addr(base: u64, db: &dstjit_sig::SignatureDb, name: &str) -> Option<usize> {
        let symbol = db.symbols.get(name)?;
        let text = symbol.rva.trim();
        let hex = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))?;
        let rva = u64::from_str_radix(&hex.replace('_', ""), 16).ok()?;
        usize::try_from(base.checked_add(rva)?).ok()
    }
    // SAFETY: 这些地址来自签名库，指向目标进程内对应签名的 Lua C API。
    Some(LuaRedirectApi {
        tolstring: unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "C" fn(*mut c_void, c_int, *mut usize) -> *const c_char,
            >(addr(base, db, "lua_tolstring")?)
        },
        pushstring: unsafe {
            std::mem::transmute::<
                usize,
                unsafe extern "C" fn(*mut c_void, *const c_char) -> *const c_char,
            >(addr(base, db, "lua_pushstring")?)
        },
        replace: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, c_int) -> c_int>(addr(
                base,
                db,
                "lua_replace",
            )?)
        },
    })
}

/// 解析加密模组 `PROTO_NOJIT` 所需的 `lua_type` / `luaJIT_setmode`。
///
/// 两者都直接取 LuaJIT 导出地址（`dstjit_vm::resolve_api`）；`luaJIT_setmode`
/// 不是 `lua_` 前缀的引擎符号，由 VM 在加载库时额外收进符号表。
fn resolve_mod_guard_api() -> Option<LuaModGuardApi> {
    let lua_type = dstjit_vm::resolve_api("lua_type")?;
    let lua_jit_setmode = dstjit_vm::resolve_api("luaJIT_setmode")?;
    Some(LuaModGuardApi {
        lua_type: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, c_int) -> c_int>(
                lua_type,
            )
        },
        lua_jit_setmode: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int>(
                lua_jit_setmode,
            )
        },
    })
}

struct ExeInfo {
    path: PathBuf,
    sha256: String,
    line: String,
}

fn exe_info() -> ExeInfo {
    let path = std::fs::read_link("/proc/self/exe")
        .or_else(|_| std::env::current_exe())
        .unwrap_or_else(|_| PathBuf::from("<unknown>"));
    match std::fs::read(&path) {
        Ok(bytes) => {
            let sha256 = sha256_hex(&bytes);
            ExeInfo {
                path: path.clone(),
                line: format!(
                    "exe: {} sha256={} size={}",
                    path.display(),
                    sha256,
                    bytes.len()
                ),
                sha256,
            }
        }
        Err(_) => ExeInfo {
            path: path.clone(),
            sha256: "unknown".into(),
            line: format!("exe: {} sha256=unknown size=0", path.display()),
        },
    }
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

/// 兼容旧名字；本单实际走 [`inject_once`]。
pub fn inject() -> bool {
    inject_once()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dstjit_common::FailSafePolicy;

    fn config(vm: GameLuaType, disable_jit_when_server: bool) -> Config {
        Config {
            lua_vm_type: vm,
            disable_jit_when_server,
            disable_game_scripts_zip: false,
            tick_probe: false,
            doctor_cache_s: 10,
            relocations: Default::default(),
            fail_safe: FailSafePolicy::RunGameAndLogError,
            log_level: "info".into(),
            signatures: None,
            sentinel_dir: PathBuf::from("/tmp/dstjit-test"),
            mods_queue: Default::default(),
        }
    }

    #[test]
    fn game_config_always_selects_game() {
        assert_eq!(
            mode_for(&config(GameLuaType::Game, false), true),
            VmMode::Game
        );
    }

    #[test]
    fn disable_jit_when_server_forces_game() {
        assert_eq!(
            mode_for(&config(GameLuaType::Jit, true), true),
            VmMode::Game
        );
    }

    #[test]
    fn failed_self_check_falls_back_to_game() {
        assert_eq!(
            mode_for(&config(GameLuaType::Jit, false), false),
            VmMode::Game
        );
    }

    #[test]
    fn verified_jit_config_selects_jit() {
        assert_eq!(
            mode_for(&config(GameLuaType::Jit, false), true),
            VmMode::Jit
        );
    }

    #[test]
    fn redirect_log_line_never_aborts_on_failure() {
        let addr = 0x1234usize;
        let (level, line) = redirect_log_line(&Err("mprotect denied".into()), addr);
        assert_eq!(level, "WARN");
        assert!(line.contains("rewrite failed"), "{line}");

        let (level, line) =
            redirect_log_line(&Ok(RedirectOutcome::Skipped("内容不符".into())), addr);
        assert_eq!(level, "WARN");
        assert!(line.contains("skipped"), "{line}");

        let (level, line) = redirect_log_line(&Ok(RedirectOutcome::Redirected), addr);
        assert_eq!(level, "INFO");
        assert_eq!(
            line,
            "io: scripts.zip redirected at 0x1234 (DEV=databundles/script1.zip)"
        );
    }
}
