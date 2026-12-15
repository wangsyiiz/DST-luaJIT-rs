//! `dstjit serve`：无登录的 HTTP 控制台后端（JSON API + 静态托管）。
//!
//! 默认只绑 `127.0.0.1:8087`；显式绑定非回环地址时启动打印 WARN。
//! 插件入口见 [`ConsolePlugin`] / [`register_plugin`]。

mod api;
mod cli;
mod config_api;
mod connect;
mod console;
mod db;
mod dev;
mod doctor;
mod error;
mod files;
mod git_config;
mod git_http;
mod ini;
mod install;
mod items;
mod metrics;
mod mod_icons;
mod mod_meta;
mod mod_options;
mod modqueue;
mod mods;
mod mod_updates;
mod players;
mod plugins;
mod process;
mod save_config;
mod saves;
mod scheduler;
mod state;
mod static_files;
mod system;
mod tick;
mod tokens;
mod upload;

// 插件公共入口：v1 没有调用方，但保留给未来插件使用。
#[allow(unused_imports)]
pub use plugins::{ConsolePlugin, register_plugin};

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::util::{CliError, absolutize};

use state::{AppState, ConsoleState};

const DEFAULT_BIND: &str = "127.0.0.1:8087";
const DEFAULT_HISTORY: usize = 600;

pub struct ServeOptions {
    pub dir: PathBuf,
    pub bind: Option<String>,
    pub static_dir: Option<PathBuf>,
    pub saves_root: Option<PathBuf>,
    pub advertise_ip: Option<String>,
    pub history: usize,
    /// `None` = 读取 `dstjit.json` 的 `tick_probe`；`Some` = CLI 覆盖。
    pub tick_probe: Option<bool>,
    pub tick_history: usize,
    /// `/api/doctor` 缓存秒数；`None` = 读取 `dstjit.json` 的 `doctor_cache_s`。
    pub doctor_cache_s: Option<u64>,
}

pub fn run(opts: ServeOptions) -> Result<(), CliError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError::install(format!("无法创建 tokio runtime: {e}")))?;
    runtime.block_on(serve(opts))
}

async fn serve(opts: ServeOptions) -> Result<(), CliError> {
    let raw_bind = opts.bind.unwrap_or_else(|| DEFAULT_BIND.to_string());
    let addr = parse_bind(&raw_bind)?;
    if !addr.ip().is_loopback() {
        process::warn_line(&format!(
            "serve: 绑定非回环地址 {addr}（无登录，局域网内任何人都能控制专服）"
        ));
    }

    let history = if opts.history == 0 {
        DEFAULT_HISTORY
    } else {
        opts.history
    };
    let saves_root = opts.saves_root.clone().unwrap_or_else(saves::default_root);
    let dir = absolutize(&opts.dir);
    db::init(&dir).map_err(|error| CliError::install(error.message))?;
    let config = dstjit_host::config::load_path(
        &crate::util::ServerPaths::new(&dir).lib.join("dstjit.json"),
    )
    .config;
    let tick_probe = opts.tick_probe.unwrap_or(config.tick_probe);
    let doctor_cache_s = opts.doctor_cache_s.unwrap_or(config.doctor_cache_s);
    let tick_history = if opts.tick_history == 0 {
        DEFAULT_HISTORY
    } else {
        opts.tick_history
    };
    let scheduler = scheduler::Scheduler::load(dir.clone());
    let state: AppState = Arc::new(ConsoleState::new(
        dir,
        scheduler.clone(),
        absolutize(&saves_root),
        opts.static_dir.as_deref().map(absolutize),
        opts.advertise_ip.clone(),
        history,
        tick_probe,
        tick_history,
        doctor_cache_s,
    ));
    scheduler.spawn_loop(state.clone());
    state.queue.spawn_loop();

    let mut router = api::router();
    plugins::apply(&mut router);
    let app = router.with_state(state.clone());

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| CliError::install(format!("无法监听 {addr}: {e}")))?;
    println!(
        "serve: listening on http://{addr} (dir={}, history={history})",
        state.dir.display(),
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| CliError::install(format!("serve 退出: {e}")))?;
    state.shutdown();
    Ok(())
}

fn parse_bind(raw: &str) -> Result<SocketAddr, CliError> {
    if let Ok(addr) = raw.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(addr) = format!("{raw}:8087").parse::<SocketAddr>() {
        return Ok(addr);
    }
    Err(CliError::usage(format!(
        "--bind 需要 IP:PORT（如 127.0.0.1:8087，实际 {raw}）"
    )))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut stream) => {
                stream.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    // graceful shutdown 之后 stop 需要一点时间，先让 axum 停止接收。
    tokio::time::sleep(Duration::from_millis(10)).await;
}
