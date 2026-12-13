//! 受控实例的启停：**每个 shard 起一个 `dstjit run` 子进程**。
//!
//! serve 不直接 spawn 专服，也不重复实现 cwd / `-conf_dir` / FIFO / 日志；
//! 这些都在 `dstjit run` 里。serve 只解析 `run --json-events` 的 stdout：
//! `shard_started` 提供真实专服 pid，`shard_exited` / `run_exit` 提供退出码。

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cluster;
use crate::log::CliLog;
use crate::serve::error::ApiError;
use crate::serve::metrics;
use crate::serve::mods::dstjit_bin;
use crate::serve::state::{AppState, Instance, RunChild, RunEvents, ShardExit, unix_now_secs};
use crate::serve::tick;
use crate::util::ServerPaths;

// debug 构建下 sign 可能耗时 1 分钟以上，给足启动时间。
const START_TIMEOUT: Duration = Duration::from_secs(120);
const STDERR_TAIL: usize = 50;

#[derive(Debug, Default)]
pub struct StartRequest {
    pub vm: Option<String>,
    pub shard: Option<String>,
    /// 新接口：按名字精确选择 shard；优先于 `shard`。
    pub shards: Option<Vec<String>>,
    pub cluster: Option<String>,
    pub skip_sign: bool,
}

/// 启动受控实例：每个选中 shard 一个 `dstjit run`。已在运行时返回 409。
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

    if let Some(vm) = &request.vm
        && vm != "jit"
        && vm != "puc"
    {
        return Err(ApiError::bad_request(format!(
            "vm 只接受 jit|puc（实际 {vm}）"
        )));
    }

    fs::create_dir_all(&paths.lib).map_err(|e| {
        ApiError::internal(format!("无法创建日志目录 {}: {e}", paths.lib.display()))
    })?;
    let log = CliLog::open(&paths.lib)
        .map_err(|e| ApiError::internal(format!("无法创建日志目录: {e}")))?;

    state.tick.clear();
    let tick_probe = state.tick.probe();
    let bin = dstjit_bin();
    let mut runs: Vec<RunChild> = Vec::new();
    let mut vm = request.vm.clone();
    for shard in &selected {
        let mut run = match spawn_run(
            state,
            &bin,
            &cluster,
            &shard.name,
            request.vm.as_deref(),
            request.skip_sign,
            tick_probe,
        ) {
            Ok(run) => run,
            Err(err) => {
                stop_runs(&mut runs, Duration::from_secs(3));
                state.tick.clear();
                return Err(err);
            }
        };
        if vm.is_none() {
            vm = run.vm();
        }
        let handle = tick::spawn_tailer(
            state.clone(),
            shard.name.clone(),
            state.log_path(&cluster.name, &shard.name),
            tick_probe,
        );
        run.tick = handle;
        runs.push(run);
    }

    let vm = vm.unwrap_or_else(|| "jit".into());
    let mut pids = serde_json::Map::new();
    for run in &runs {
        if let Some(pid) = run.server_pid() {
            pids.insert(run.shard.clone(), json!(pid));
        }
    }
    let instance = Instance {
        vm: vm.clone(),
        cluster_name: cluster.name.clone(),
        started_unix: unix_now_secs(),
        runs,
    };
    if let Err(mut rejected) = state.install_instance(instance) {
        stop_runs(&mut rejected.runs, Duration::from_secs(3));
        state.tick.clear();
        return Err(ApiError::conflict("已有受控实例在运行"));
    }
    // 本次运行是否真的在采样：启动时探针开启才为 true。
    state.tick.set_active(tick_probe);
    // 清空上一轮缓冲并立即开采样；之后即使无人请求 /api/metrics 也持续 1s 采样。
    let generation = state.start_metrics();
    metrics::spawn_sampler(state.clone(), generation);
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

/// 停止受控实例：向选中的 `dstjit run` 子进程发 SIGTERM，等其退出。
/// 空 `shards` = 全部；子集只停对应 run，其余继续运行。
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

/// 起一个 `dstjit run --shard <name> --json-events`，等它报告真实专服 pid。
fn spawn_run(
    state: &AppState,
    bin: &PathBuf,
    cluster: &cluster::Cluster,
    shard: &str,
    vm: Option<&str>,
    skip_sign: bool,
    tick_probe: bool,
) -> Result<RunChild, ApiError> {
    let mut cmd = Command::new(bin);
    cmd.arg("run")
        .arg("--dir")
        .arg(&state.dir)
        .arg("--cluster")
        .arg(&cluster.root)
        .arg("--shard")
        .arg(shard)
        .arg("--json-events")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(vm) = vm {
        cmd.arg("--vm").arg(vm);
    }
    if skip_sign {
        cmd.arg("--skip-sign");
    }
    if tick_probe {
        cmd.env("DSTJIT_TICK_PROBE", "1");
    } else {
        cmd.env_remove("DSTJIT_TICK_PROBE");
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| ApiError::internal(format!("无法启动 dstjit run: {e}")))?;
    let events = Arc::new(Mutex::new(RunEvents::default()));
    let stdout_thread = child
        .stdout
        .take()
        .map(|stdout| spawn_event_reader(stdout, events.clone()));
    let stderr_thread = child
        .stderr
        .take()
        .map(|stderr| spawn_stderr_reader(stderr, events.clone()));

    let mut run = RunChild {
        shard: shard.to_string(),
        child,
        events,
        stdout_thread,
        stderr_thread,
        tick: None,
    };
    let deadline = Instant::now() + START_TIMEOUT;
    let mut early: Option<ExitStatus> = None;
    loop {
        if run.server_pid().is_some() {
            return Ok(run);
        }
        match run.child.try_wait() {
            Ok(Some(status)) => {
                early = Some(status);
                break;
            }
            Ok(None) => {}
            Err(e) => {
                stop_runs(std::slice::from_mut(&mut run), Duration::from_secs(3));
                return Err(ApiError::internal(format!(
                    "等待 dstjit run（{shard}）失败: {e}"
                )));
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    if let Some(status) = early {
        run.finish();
        let tail = run.stderr_tail();
        let suffix = if tail.is_empty() {
            String::new()
        } else {
            format!("；stderr: {tail}")
        };
        let code = run.run_exit().or(status.code());
        state.record_start_failure(shard, code, status.signal(), "start_failed");
        if tail.contains("console channel") {
            return Err(ApiError::conflict(tail));
        }
        return Err(ApiError::internal(format!(
            "dstjit run（{shard}）在专服启动前退出（code={:?}, signal={:?}）{suffix}",
            status.code(),
            status.signal()
        )));
    }

    // 超时：先停 run（它会清理 FIFO/子进程），再 join 读线程。
    stop_runs(std::slice::from_mut(&mut run), Duration::from_secs(3));
    let tail = run.stderr_tail();
    let suffix = if tail.is_empty() {
        String::new()
    } else {
        format!("；stderr: {tail}")
    };
    let code = run.run_exit();
    let signal = if code.is_some() {
        None
    } else {
        run.shard_exit().and_then(|exit| exit.signal)
    };
    state.record_start_failure(shard, code, signal, "start_timeout");
    Err(ApiError::internal(format!(
        "dstjit run（{shard}）{}s 内未报告 shard_started{suffix}",
        START_TIMEOUT.as_secs()
    )))
}

fn spawn_event_reader<R: Read + Send + 'static>(
    reader: R,
    events: Arc<Mutex<RunEvents>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let mut events = events.lock().unwrap_or_else(|e| e.into_inner());
            match value.get("event").and_then(Value::as_str) {
                Some("shard_started") => {
                    events.server_pid = value
                        .get("pid")
                        .and_then(Value::as_u64)
                        .map(|pid| pid as u32);
                    events.vm = value
                        .get("vm")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                }
                Some("shard_exited") => {
                    events.server_pid = None;
                    events.shard_exit = Some(ShardExit {
                        code: value
                            .get("code")
                            .and_then(Value::as_i64)
                            .map(|code| code as i32),
                        signal: value
                            .get("signal")
                            .and_then(Value::as_i64)
                            .map(|signal| signal as i32),
                    });
                }
                Some("run_exit") => {
                    events.run_exit = value
                        .get("code")
                        .and_then(Value::as_i64)
                        .map(|code| code as i32);
                }
                _ => {}
            }
        }
    })
}

fn spawn_stderr_reader<R: Read + Send + 'static>(
    reader: R,
    events: Arc<Mutex<RunEvents>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let reader = BufReader::new(reader);
        for line in reader.lines().map_while(Result::ok) {
            let mut events = events.lock().unwrap_or_else(|e| e.into_inner());
            events.stderr_tail.push_back(line);
            while events.stderr_tail.len() > STDERR_TAIL {
                events.stderr_tail.pop_front();
            }
        }
    })
}

fn stop_runs(runs: &mut [RunChild], timeout: Duration) {
    let mut processes: Vec<&mut Child> = runs.iter_mut().map(|run| &mut run.child).collect();
    let _ = crate::run::stop_children(&mut processes, true, timeout);
    drop(processes);
    for run in runs.iter_mut() {
        run.finish();
    }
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
