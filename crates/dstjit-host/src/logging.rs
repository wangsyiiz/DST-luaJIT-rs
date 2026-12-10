//! 日志：stderr + 文件（专服无人值守，文件是唯一事后证据）。
//!
//! 上游按进程分文件：`DontStarveInjector_client.log` / `_server.log` / `_server_master|caves.log`。

use std::path::PathBuf;
use std::sync::OnceLock;

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init(default_level: &str) {
    let filter = std::env::var("DSTJIT_LOG").unwrap_or_else(|_| default_level.to_string());
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(filter))
        .target(env_logger::Target::Stdout)
        .try_init();
}

pub fn set_log_path(p: PathBuf) {
    let _ = LOG_PATH.set(p);
}

pub fn log_path() -> Option<&'static PathBuf> {
    LOG_PATH.get()
}
