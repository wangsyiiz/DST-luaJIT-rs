//! 受控实例的启停：复用 `cluster` 发现与 `run` 的 wrapper/环境变量语义。

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cluster;
use crate::log::CliLog;
use crate::run;
use crate::serve::error::ApiError;
use crate::serve::state::{AppState, Instance, ShardChild};
use crate::util::{ServerPaths, is_wrapper};

#[derive(Debug, Default)]
pub struct StartRequest {
    pub vm: Option<String>,
    pub shard: Option<String>,
    /// 新接口：按名字精确选择 shard；优先于 `shard`。
    pub shards: Option<Vec<String>>,
    pub cluster: Option<String>,
    pub skip_sign: bool,
}

/// 启动一个受控实例。已在运行时返回 409。
pub fn start(state: &AppState, request: StartRequest) -> Result<Value, ApiError> {
    let _lifecycle = state.lifecycle();
    state.refresh();
    if state.running() {
        return Err(ApiError::conflict(
            "已有受控实例在运行；同一时刻只允许一个（先 stop）",
        ));
    }

    let paths = ServerPaths::new(&state.dir);
    if !paths.root.is_dir() {
        return Err(ApiError::bad_request(format!(
            "服务器目录不存在: {}",
            paths.root.display()
        )));
    }
    if !paths.entry.is_file() {
        return Err(ApiError::bad_request(format!(
            "找不到服务器入口: {}",
            paths.entry.display()
        )));
    }

    let cluster = match request.cluster.as_deref() {
        Some(name)
            if crate::serve::saves::is_save_name(name) && state.saves_root.join(name).is_dir() =>
        {
            crate::serve::saves::load_cluster(state, name)?
        }
        Some(name) => cluster::resolve(&paths.root, Some(name))?,
        None => {
            let active = crate::serve::saves::active_cluster(state)
                .ok_or_else(|| ApiError::conflict("select a save first"))?;
            crate::serve::saves::load_cluster(state, &active).map_err(|err| {
                if err.status == axum::http::StatusCode::NOT_FOUND {
                    ApiError::conflict(format!(
                        "select a save first: active save `{active}` 不存在"
                    ))
                } else {
                    err
                }
            })?
        }
    };
    let selected: Vec<cluster::Shard> = match &request.shards {
        Some(names) => select_named_shards(&cluster, names)?,
        None => {
            let selector = request.shard.as_deref().unwrap_or("all");
            cluster::select_shards(&cluster, Some(selector))?
                .into_iter()
                .cloned()
                .collect()
        }
    };

    let real = if is_wrapper(&paths.entry) {
        let backup = paths.backup();
        if !backup.is_file() {
            return Err(ApiError::internal(format!(
                "入口是 wrapper 但真身缺失: {}",
                backup.display()
            )));
        }
        backup
    } else {
        paths.entry.clone()
    };

    let mut vm = request
        .vm
        .or_else(|| run::configured_vm(&paths.lib))
        .unwrap_or_else(|| "jit".into());
    if vm != "jit" && vm != "puc" {
        return Err(ApiError::bad_request(format!(
            "vm 只接受 jit|puc（实际 {vm}）"
        )));
    }

    fs::create_dir_all(&paths.lib).map_err(|e| {
        ApiError::internal(format!("无法创建日志目录 {}: {e}", paths.lib.display()))
    })?;
    let log = CliLog::open(&paths.lib)
        .map_err(|e| ApiError::internal(format!("无法创建日志目录: {e}")))?;

    if !request.skip_sign {
        match run::sign_and_check(&real, &paths.lib, &log) {
            Ok(()) => log.line("INFO", "serve", "SERVE_SIGN", "ok"),
            Err(e) => {
                warn_line(&format!("serve: sign failed ({e}); 降级 puc"));
                log.line("WARN", "serve", "SERVE_SIGN_DEGRADE", &e);
                vm = "puc".into();
            }
        }
    } else {
        log.line("INFO", "serve", "SERVE_SIGN_SKIP", "skip-sign");
    }

    let mut children: Vec<ShardChild> = Vec::new();
    for shard in &selected {
        let shard_log = state.log_path(&cluster.name, &shard.name);
        if let Err(e) = File::create(&shard_log).and_then(|mut file| {
            writeln!(
                file,
                "shard={} vm={} cluster={} source=serve",
                shard.name, vm, cluster.name
            )
        }) {
            kill_all(&mut children);
            return Err(ApiError::internal(format!(
                "创建日志 {} 失败: {e}",
                shard_log.display()
            )));
        }

        let mut cmd = Command::new(&paths.entry);
        cmd.current_dir(&paths.bin64);
        cmd.arg("-shard").arg(&shard.name);
        if let Some(klei) = crate::util::home_klei_base()
            && let Some(conf_dir) = crate::util::conf_dir_for_cluster(&cluster.root, &klei)
        {
            cmd.arg("-conf_dir").arg(conf_dir);
        }
        cmd.arg("-cluster")
            .arg(&cluster.name)
            .env("DSTJIT_LUA_VM", &vm)
            .env("DSTJIT_LOG_PATH", &shard_log)
            .env("DSTJIT_CONFIG", paths.lib.join("dstjit.json"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                kill_all(&mut children);
                return Err(ApiError::internal(format!(
                    "启动 shard {} 失败（{}）: {e}",
                    shard.name,
                    paths.entry.display()
                )));
            }
        };
        let pid = child.id();
        let label = format!("{}/{}", cluster.name, shard.name);
        if let Some(stdout) = child.stdout.take() {
            run::spawn_reader(stdout, shard_log.clone(), label.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            run::spawn_reader(stderr, shard_log.clone(), label);
        }
        children.push(ShardChild {
            shard: shard.name.clone(),
            pid,
            child,
        });
    }

    let mut pids = serde_json::Map::new();
    for child in &children {
        pids.insert(child.shard.clone(), json!(child.pid));
    }
    let instance = Instance {
        vm: vm.clone(),
        cluster_name: cluster.name.clone(),
        started_unix: crate::serve::state::unix_now_secs(),
        children,
    };
    if let Err(mut rejected) = state.install_instance(instance) {
        kill_all(&mut rejected.children);
        return Err(ApiError::conflict("已有受控实例在运行"));
    }
    log.line(
        "INFO",
        "serve",
        "SERVE_START",
        &format!(
            "vm={vm} cluster={} pids={}",
            cluster.name,
            pids_value(&pids)
        ),
    );
    Ok(json!({
        "ok": true,
        "running": true,
        "pids": pids,
        "shards": selected.iter().map(|shard| shard.name.clone()).collect::<Vec<_>>(),
        "vm": vm,
        "cluster": cluster.name,
    }))
}

/// 停止受控实例：graceful=true 走 SIGTERM → 超时 SIGKILL；false 直接 SIGKILL。
pub fn stop(
    state: &AppState,
    graceful: bool,
    timeout_s: f64,
    shards: Option<Vec<String>>,
) -> Result<Value, ApiError> {
    let _lifecycle = state.lifecycle();
    state.refresh();
    if !state.running() {
        return Err(ApiError::conflict("没有正在运行的受控实例"));
    }
    let timeout = Duration::from_secs_f64(timeout_s.clamp(0.0, 3600.0));
    let selected = match shards {
        Some(names) if !names.is_empty() => {
            let mut seen = HashSet::new();
            let names: Vec<String> = names
                .into_iter()
                .filter(|name| seen.insert(name.clone()))
                .collect();
            let cluster_name = state
                .current_cluster_name()
                .ok_or_else(|| ApiError::conflict("没有正在运行的受控实例"))?;
            let cluster = state.resolve_cluster(Some(&cluster_name))?;
            let candidates = cluster.candidates();
            for name in &names {
                if !cluster.shards.iter().any(|shard| &shard.name == name) {
                    return Err(ApiError::bad_request(format!(
                        "未知 shard `{name}`；候选: {candidates}"
                    )));
                }
            }
            Some(names)
        }
        _ => None,
    };
    let outcome = state
        .stop_selected(selected.as_deref(), graceful, timeout)
        .ok_or_else(|| ApiError::conflict("没有正在运行的受控实例"))?;
    Ok(json!({
        "ok": true,
        "last_exit": outcome.last_exit.map(|exit| exit.to_json()).unwrap_or(Value::Null),
        "shards": outcome.stopped,
    }))
}

fn select_named_shards(
    cluster: &cluster::Cluster,
    names: &[String],
) -> Result<Vec<cluster::Shard>, ApiError> {
    let candidates = cluster.candidates();
    if names.is_empty() {
        return Err(ApiError::bad_request(format!(
            "shards 不能为空；候选: {candidates}"
        )));
    }
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    for name in names {
        if !seen.insert(name.clone()) {
            return Err(ApiError::bad_request(format!(
                "重复的 shard `{name}`；候选: {candidates}"
            )));
        }
        let Some(shard) = cluster.shards.iter().find(|shard| &shard.name == name) else {
            return Err(ApiError::bad_request(format!(
                "未知 shard `{name}`；候选: {candidates}"
            )));
        };
        selected.push(shard.clone());
    }
    let masters = selected.iter().filter(|shard| shard.is_master).count();
    if masters != 1 {
        return Err(ApiError::bad_request(format!(
            "shards 必须恰好包含一个 is_master shard（实际 {masters}）；候选: {candidates}"
        )));
    }
    Ok(selected)
}

fn kill_all(children: &mut Vec<ShardChild>) {
    for child in children.iter_mut() {
        let _ = child.child.kill();
        let _ = child.child.wait();
    }
    children.clear();
}

fn pids_value(pids: &serde_json::Map<String, Value>) -> String {
    pids.iter()
        .map(|(shard, pid)| format!("{shard}={pid}"))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn warn_line(message: &str) {
    eprintln!("WARN {message}");
    log::warn!("{message}");
}
