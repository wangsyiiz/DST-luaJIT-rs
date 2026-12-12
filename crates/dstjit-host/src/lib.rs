//! 注入器宿主（`libInjector.so` 的真身）。
//!
//! 当前冒烟链（#6）：
//!   壳/`LD_PRELOAD` stub → `HookStartupEntry()` → 配置 + sentinel 检查
//!   → 装 `chdir` 钩子 → 游戏 `chdir("../data")` → 冒烟注入（不换 VM）
//!
//! 只有一个导出：`HookStartupEntry`。

pub mod config;
pub mod crash;
pub mod inject;
pub mod io_hooks;
pub mod logging;
pub mod plugin;
pub mod puc_dump;
pub mod seams;
pub mod tick_probe;
pub mod vm_wire;

pub use inject::inject;
pub use seams::{Phase, PluginDesc};

#[unsafe(no_mangle)]
pub extern "C" fn HookStartupEntry() -> bool {
    // 任何 panic 都不许跨 FFI 边界
    std::panic::catch_unwind(inject::install_startup_hook).unwrap_or_else(|e| {
        eprintln!("[dstjit] HookStartupEntry panicked: {e:?}");
        false
    })
}
