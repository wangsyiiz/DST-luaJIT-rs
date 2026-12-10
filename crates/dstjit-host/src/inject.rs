//! 注入主链（#10）：配置 → 崩溃护栏 → 装 `chdir` 钩子 → 命中 `../data`
//! → 免费自检（build_id / 签名 / FDE / 双锚）→ 选 VM 模式 → 写 sentinel
//! → 调 trampoline 返回原 `chdir`。
//!
//! 本单 `mode=game`：不替换任何 Lua API、不 dlopen LuaJIT。`mode=jit`
//! 的 state_create 初始化留给 #11（代码里保留 TODO）。

use std::ffi::{CStr, c_char, c_int};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use dstjit_common::GameLuaType;

use crate::config::{self, Config};
use crate::crash::{Sentinel, SentinelState};
use crate::logging;

type ChdirFn = unsafe extern "C" fn(*const c_char) -> c_int;

static CONFIG: OnceLock<Config> = OnceLock::new();
static INSTALLED: OnceLock<dstjit_hook::Installed> = OnceLock::new();
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static INJECTED: AtomicBool = AtomicBool::new(false);

/// 安装启动钩子。顺序写死：日志路径 → 配置 → sentinel 检查 → 装钩。
pub fn install_startup_hook() -> bool {
    if HOOK_INSTALLED.swap(true, Ordering::AcqRel) {
        return true;
    }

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

    // 4. 免费能力自检：build_id + pattern 唯一 + FDE 入口 + 双锚距离。
    //    纯源码内联调用（不 fork/exec 子进程）。
    let check = self_check(&exe.path, config);
    let mode = mode_for(config, check.ok);

    // 5/6. 本单不替换 API：game 只写一行；jit 分支留 TODO(#11)。
    match mode {
        VmMode::Game => logging::append_line("INFO", "vm: mode=game (no api replacement)"),
        VmMode::Jit => {
            // TODO(#11): 这里调用 dstjit-vm 的 state_create 初始化；本单不启用。
            logging::append_line(
                "INFO",
                "vm: mode=jit (state_create TODO #11; no api replacement)",
            );
        }
    }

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
            fail_safe: FailSafePolicy::RunGameAndLogError,
            log_level: "info".into(),
            signatures: None,
            sentinel_dir: PathBuf::from("/tmp/dstjit-test"),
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
}
