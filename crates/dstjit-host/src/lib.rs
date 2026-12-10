//! 注入器宿主（`libInjector.so` 的真身）。
//!
//! 启动链（`docs/03-injection.md`）：
//!   壳/`LD_PRELOAD` stub → `HookStartupEntry()` → 装 `chdir` 钩子
//!   → 游戏 `chdir("../data")` → `inject()` → 配置 → 签名 → VM 替换 → 兼容层
//!
//! 只有一个导出：`HookStartupEntry`。

pub mod config;
pub mod crash;
pub mod inject;
pub mod logging;
pub mod plugin;
pub mod puc_dump;

pub use inject::inject;

#[unsafe(no_mangle)]
pub extern "C" fn HookStartupEntry() -> bool {
    // 任何 panic 都不许跨 FFI 边界
    std::panic::catch_unwind(inject::install_startup_hook).unwrap_or_else(|e| {
        eprintln!("[dstjit] HookStartupEntry panicked: {e:?}");
        false
    })
}
