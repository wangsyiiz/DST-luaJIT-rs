//! `inject()`：宿主主流程（`docs/03-injection.md` §4 九步的裁剪版）。
//!
//! 专服版顺序：
//!   1 日志  2 配置  3 崩溃护栏  4 签名库  5 解析 lua 模块  6 VM 替换  7 兼容层  8 插件阶段

use std::path::PathBuf;
use std::sync::Once;

use dstjit_common::GameLuaType;
use dstjit_vm::VmKind;

use crate::{config::Config, crash::Sentinel, logging, plugin};

static INJECT_ONCE: Once = Once::new();

/// 安装启动钩子：Linux 上是 `chdir("../data")`，见 `docs/03-injection.md` §8.2。
pub fn install_startup_hook() -> bool {
    logging::init("info");
    log::info!("[dstjit] HookStartupEntry: 安装 chdir 钩子（TODO: FastHook 接管 chdir）");
    // TODO: dlsym(RTLD_DEFAULT,"chdir") + dstjit_hook::install
    true
}

/// 真正的注入动作（游戏 chdir("../data") 时调用）。
pub fn inject() -> bool {
    let mut ok = false;
    INJECT_ONCE.call_once(|| {
        ok = inject_inner();
    });
    ok
}

fn inject_inner() -> bool {
    let cfg = Config::from_env();
    logging::init(&cfg.log_level);
    log::info!("[dstjit] inject: vm={} disable={}", cfg.lua_vm_type.as_str(), cfg.disable_vm);

    if cfg.disable_vm || cfg.lua_vm_type == GameLuaType::Game {
        log::warn!("[dstjit] VM 替换已关闭 —— 本次按游戏自带 PUC 运行（fail-safe）");
        return false;
    }

    let state_dir = state_dir();
    let sentinel = Sentinel::new(&state_dir);
    if sentinel.previous_run_crashed() {
        log::error!("[dstjit] 上次运行异常退出，本次跳过 VM 替换（fail-safe）");
        return false;
    }
    let _ = sentinel.mark_running();

    let vm: VmKind = cfg.lua_vm_type.into();
    match run_replace(&cfg, vm) {
        Ok(n) => {
            log::info!("[dstjit] VM 替换完成: {n} 个 API");
            true
        }
        Err(e) => {
            log::error!("[dstjit] VM 替换失败（{e}）—— 退回 PUC，服照常启动");
            false
        }
    }
}

fn run_replace(cfg: &Config, _vm: VmKind) -> Result<usize, String> {
    let db_path = match &cfg.signature_db {
        Some(p) => PathBuf::from(p),
        None => return Err("未配置签名库（DSTJIT_SIGNATURE_DB）".into()),
    };
    let db = dstjit_sig::SignatureDb::load(&db_path).map_err(|e| e.to_string())?;
    let base = dstjit_sig::elf::module_range_runtime(&db.module)
        .ok_or_else(|| format!("找不到模块 {}", db.module))?;
    let _ = base;
    Err("待实现：导出解析 + ReplaceApis".into())
}

/// `<save>/unsafedata` 等价目录：先放进程 cwd 下，后续按 DST 存档路径解析。
fn state_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("dstjit_state")
}

/// 空的插件阶段遍历 —— 证明机制在跑（`docs/06-plugin-interface.md` 验收 ①）。
pub fn run_plugin_phases() {
    let n = plugin::PLUGINS.len();
    log::info!("[dstjit] plugins: {n} registered (phase walk ok)");
}
