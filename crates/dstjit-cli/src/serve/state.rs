//! `dstjit serve` 的共享状态：受控实例、最后退出记录、指标环形缓冲。

use std::collections::VecDeque;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::cluster::Cluster;
use crate::serve::doctor::DoctorCache;
use crate::serve::install::InstallCache;
use crate::serve::modqueue::ModQueue;
use crate::serve::mods::ModJobs;
use crate::serve::mod_updates::ModUpdatesCache;
use crate::serve::tick::TickStore;

/// `axum` 状态类型。插件 `register` 收到的 Router 也使用它。
pub type AppState = Arc<ConsoleState>;
pub type Router = axum::Router<AppState>;

pub struct ConsoleState {
    /// 服务器根目录。
    pub dir: PathBuf,
    /// 定时任务。
    pub scheduler: Arc<crate::serve::scheduler::Scheduler>,
    /// 模组下载任务（`dstjit mod add` 子进程）。
    pub mod_jobs: ModJobs,
    /// 模组下载/更新队列。
    pub queue: Arc<ModQueue>,
    /// `/api/saves/{cluster}/mod-updates` 的 3600s 缓存。
    pub mod_updates: Arc<ModUpdatesCache>,
    /// 存档根目录（`Cluster_*` 所在目录）。
    pub saves_root: PathBuf,
    /// 对外公布的连接 IP（可空，空则自动探测）。
    pub advertise_ip: Option<String>,
    /// 前端 `dist` 目录（可空）。
    pub static_dir: Option<PathBuf>,
    /// 指标环形缓冲容量。
    pub history: usize,
    /// `DSTJIT_TICK` 探针数据（每 shard 窗口环形缓冲）。
    pub tick: TickStore,
    /// `/api/doctor` 结果短 TTL 缓存。
    pub doctor_cache: DoctorCache,
    /// `/api/install` 结果短 TTL 缓存。
    pub install_cache: InstallCache,
    /// 结构化日志解析缓存（按日志路径增量保存 offset 与解析状态）。
    pub log_struct: crate::serve::log_struct::LogStructCache,
    /// serve 进程启动时刻。
    pub started: Instant,
    /// start/stop 串行化：同一时刻只允许一个受控实例。
    pub lifecycle: Mutex<()>,
    instance: Mutex<Option<Instance>>,
    last_exit: Mutex<Option<LastExit>>,
    last_vm: Mutex<Option<String>>,
    last_cluster: Mutex<Option<String>>,
    metrics: Mutex<MetricsRing>,
    metrics_active: AtomicBool,
    metrics_generation: AtomicU64,
    /// 每次成功安装受控实例递增，作为一次运行的稳定标识。
    run_seq: AtomicU64,
}

pub struct Instance {
    pub vm: String,
    pub cluster_name: String,
    pub started_unix: u64,
    /// 每个 shard 一个 `dstjit run` 子进程。
    pub runs: Vec<RunChild>,
}

pub struct RunChild {
    pub shard: String,
    pub child: Child,
    /// `dstjit run --json-events` 解析出的事件状态。
    pub events: Arc<Mutex<RunEvents>>,
    pub stdout_thread: Option<JoinHandle<()>>,
    pub stderr_thread: Option<JoinHandle<()>>,
    pub tick: Option<crate::serve::tick::TailHandle>,
}

#[derive(Default)]
pub struct RunEvents {
    /// 专服进程 pid（来自 `shard_started`）。
    pub server_pid: Option<u32>,
    /// `run` 实际采用的 VM（签名失败时可能降级为 puc）。
    pub vm: Option<String>,
    /// 该 shard 的 `shard_exited`。
    pub shard_exit: Option<ShardExit>,
    /// `run_exit` 的退出码。
    pub run_exit: Option<i32>,
    /// 最近的 stderr 尾部（启动失败时回传给 API 调用方）。
    pub stderr_tail: VecDeque<String>,
}

#[derive(Clone, Debug)]
pub struct ShardExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl RunChild {
    /// run 进程已退出后收尾：停 tick tail、等事件/stderr 读线程结束。
    pub fn finish(&mut self) {
        if let Some(handle) = self.tick.take() {
            handle.stop.store(true, Ordering::Relaxed);
            let _ = handle.thread.join();
        }
        if let Some(handle) = self.stdout_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }

    pub fn server_pid(&self) -> Option<u32> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .server_pid
    }

    pub fn vm(&self) -> Option<String> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .vm
            .clone()
    }

    pub fn stderr_tail(&self) -> String {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stderr_tail
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn shard_exit(&self) -> Option<ShardExit> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .shard_exit
            .clone()
    }

    pub fn run_exit(&self) -> Option<i32> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run_exit
    }
}

impl Drop for RunChild {
    fn drop(&mut self) {
        if let Some(handle) = self.tick.as_ref() {
            handle.stop.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Debug)]
pub struct LastExit {
    pub shard: String,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub at: u64,
    pub reason: String,
}

impl LastExit {
    pub fn to_json(&self) -> Value {
        json!({
            "shard": self.shard,
            "code": self.code,
            "signal": self.signal,
            "at": self.at,
            "reason": self.reason,
        })
    }
}

pub struct StopOutcome {
    /// 本次实际停掉的 shard。
    pub stopped: Vec<String>,
    /// 仅在本次操作把实例全部停掉时写入。
    pub last_exit: Option<LastExit>,
}

#[derive(Clone, Debug)]
pub struct CoreSample {
    pub core: u32,
    pub cpu_pct: f64,
}

impl CoreSample {
    pub fn to_json(&self) -> Value {
        json!({ "core": self.core, "cpu_pct": self.cpu_pct })
    }
}

#[derive(Clone, Debug)]
pub struct ShardSample {
    pub name: String,
    pub cpu_pct: f64,
    pub rss_kb: u64,
    pub cores: Vec<CoreSample>,
}

impl ShardSample {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "cpu_pct": self.cpu_pct,
            "rss_kb": self.rss_kb,
            "cores": self.cores.iter().map(CoreSample::to_json).collect::<Vec<_>>(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    /// Unix 秒。
    pub t: u64,
    pub cpu_pct: f64,
    pub rss_kb: u64,
    /// 本样本实际采到的 shard；已退出的 shard 不出现。
    pub shards: Vec<ShardSample>,
}

impl Sample {
    pub fn to_json(&self) -> Value {
        json!({
            "t": self.t,
            "cpu_pct": self.cpu_pct,
            "rss_kb": self.rss_kb,
            "shards": self.shards.iter().map(ShardSample::to_json).collect::<Vec<_>>(),
        })
    }
}

struct MetricsRing {
    samples: VecDeque<Sample>,
}

impl ConsoleState {
    pub fn new(
        dir: PathBuf,
        scheduler: Arc<crate::serve::scheduler::Scheduler>,
        saves_root: PathBuf,
        static_dir: Option<PathBuf>,
        advertise_ip: Option<String>,
        history: usize,
        tick_probe: bool,
        tick_history: usize,
        doctor_cache_s: u64,
    ) -> Self {
        let mod_updates = Arc::new(ModUpdatesCache::new());
        Self {
            queue: Arc::new(ModQueue::new(&dir, mod_updates.clone())),
            mod_updates,
            dir,
            scheduler,
            mod_jobs: ModJobs::new(),
            saves_root,
            static_dir,
            advertise_ip,
            history: history.max(1),
            tick: TickStore::new(tick_probe, tick_history),
            doctor_cache: DoctorCache::new(Duration::from_secs(doctor_cache_s)),
            install_cache: InstallCache::new(),
            log_struct: crate::serve::log_struct::LogStructCache::new(),
            started: Instant::now(),
            lifecycle: Mutex::new(()),
            instance: Mutex::new(None),
            last_exit: Mutex::new(None),
            last_vm: Mutex::new(None),
            last_cluster: Mutex::new(None),
            metrics: Mutex::new(MetricsRing {
                samples: VecDeque::with_capacity(history.max(1)),
            }),
            metrics_active: AtomicBool::new(false),
            metrics_generation: AtomicU64::new(0),
            run_seq: AtomicU64::new(0),
        }
    }

    pub fn lifecycle(&self) -> MutexGuard<'_, ()> {
        self.lifecycle.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn uptime_s(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub fn metrics_active(&self) -> bool {
        self.metrics_active.load(Ordering::SeqCst)
    }

    /// 受控实例启动时调用：开新采样代号并清空上一轮缓冲。
    pub fn start_metrics(&self) -> u64 {
        self.metrics_active.store(true, Ordering::SeqCst);
        let generation = self.metrics_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .samples
            .clear();
        generation
    }

    /// 采样线程是否仍属于当前运行轮次。
    pub fn metrics_generation_matches(&self, generation: u64) -> bool {
        self.metrics_active() && self.metrics_generation.load(Ordering::SeqCst) == generation
    }

    /// 受控实例停止（stop 或自行退出）时调用：只停采样，保留本轮缓冲供图表冻结显示。
    pub fn stop_metrics(&self) {
        self.metrics_active.store(false, Ordering::SeqCst);
        self.metrics_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn set_last_meta(&self, vm: &str, cluster: &str) {
        *self.last_vm.lock().unwrap_or_else(|e| e.into_inner()) = Some(vm.to_string());
        *self.last_cluster.lock().unwrap_or_else(|e| e.into_inner()) = Some(cluster.to_string());
    }

    pub fn last_cluster_name(&self) -> Option<String> {
        if let Some(instance) = self
            .instance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return Some(instance.cluster_name.clone());
        }
        self.last_cluster
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 当前实例的 cluster（不包含历史回退）。
    pub fn current_cluster_name(&self) -> Option<String> {
        self.instance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|instance| instance.cluster_name.clone())
    }

    /// 用 `--dir` 与指定的 cluster 名解析 cluster；缺省回退到最近一次实例。
    pub fn resolve_cluster(
        &self,
        explicit: Option<&str>,
    ) -> Result<Cluster, crate::util::CliError> {
        if let Some(name) = explicit {
            if crate::serve::saves::is_save_name(name) && self.saves_root.join(name).is_dir() {
                return crate::cluster::resolve_root(&self.saves_root.join(name));
            }
            return crate::cluster::resolve(&self.dir, Some(name));
        }
        if let Some(active) = crate::serve::saves::active_cluster(self)
            && self.saves_root.join(&active).is_dir()
            && let Ok(cluster) = crate::cluster::resolve_root(&self.saves_root.join(&active))
        {
            return Ok(cluster);
        }
        let fallback = self.last_cluster_name();
        crate::cluster::resolve(&self.dir, fallback.as_deref())
    }

    /// 当前实例的 VM；没有运行中的实例时为 None。
    pub fn current_vm(&self) -> Option<String> {
        self.instance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|instance| instance.vm.clone())
    }

    pub fn install_instance(&self, instance: Instance) -> Result<(), Box<Instance>> {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Err(Box::new(instance));
        }
        self.run_seq.fetch_add(1, Ordering::SeqCst);
        self.set_last_meta(&instance.vm, &instance.cluster_name);
        *guard = Some(instance);
        Ok(())
    }

    /// 运行中追加 shard：把新起的 run 并入当前实例；实例已停止则原样退回。
    pub fn append_runs(&self, mut runs: Vec<RunChild>) -> Result<(), Vec<RunChild>> {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let Some(instance) = guard.as_mut() else {
            return Err(runs);
        };
        instance.runs.append(&mut runs);
        Ok(())
    }

    /// 当前或最近一次运行的标识；从未启动为 0。前端用它区分两轮运行。
    pub fn run_id(&self) -> u64 {
        self.run_seq.load(Ordering::SeqCst)
    }

    /// 回收已退出的 run 子进程；全部退出后清空实例并写 `last_exit`。
    pub fn refresh(&self) {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let Some(instance) = guard.as_mut() else {
            return;
        };
        let mut exited = Vec::new();
        let mut index = 0;
        while index < instance.runs.len() {
            match instance.runs[index].child.try_wait() {
                Ok(Some(status)) => {
                    let mut run = instance.runs.remove(index);
                    run.finish();
                    exited.push((run, Some(status)));
                }
                Ok(None) => index += 1,
                Err(_) => {
                    let mut run = instance.runs.remove(index);
                    run.finish();
                    exited.push((run, None));
                }
            }
        }
        let drained = instance.runs.is_empty();
        if drained {
            *guard = None;
        }
        drop(guard);
        if !drained {
            return;
        }
        self.tick.set_active(false);
        self.stop_metrics();
        if let Some((run, status)) = exited.pop() {
            self.record_run_exit(&run, status, "exited");
        }
    }

    /// 当前存活 shard → 专服 pid。会先回收已退出进程。
    pub fn live_pids(&self) -> Vec<(String, u32)> {
        self.refresh();
        let guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map(|instance| {
                instance
                    .runs
                    .iter()
                    .filter_map(|run| run.server_pid().map(|pid| (run.shard.clone(), pid)))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn running(&self) -> bool {
        self.refresh();
        self.instance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|instance| !instance.runs.is_empty())
    }

    /// `GET /api/state` 的 JSON。
    pub fn state_json(&self) -> Value {
        self.refresh();
        let run_id = self.run_id();
        let guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let last_exit = self
            .last_exit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(LastExit::to_json)
            .unwrap_or(Value::Null);
        match guard.as_ref() {
            Some(instance) => {
                let mut pids = serde_json::Map::new();
                for run in &instance.runs {
                    if let Some(pid) = run.server_pid() {
                        pids.insert(run.shard.clone(), json!(pid));
                    }
                }
                json!({
                    "running": true,
                    "pids": pids,
                    "vm": instance.vm,
                    "cluster": instance.cluster_name,
                    "dir": self.dir.to_string_lossy(),
                    "uptime_s": unix_now_secs().saturating_sub(instance.started_unix),
                    "last_exit": last_exit,
                    "tick_probe": self.tick.probe(),
                    "tick_active": self.tick.active(),
                    "metrics_active": self.metrics_active(),
                    "run_id": run_id,
                })
            }
            None => json!({
                "running": false,
                "pids": {},
                "vm": self.last_vm.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                "cluster": self.last_cluster.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                "dir": self.dir.to_string_lossy(),
                "uptime_s": 0,
                "last_exit": last_exit,
                "tick_probe": self.tick.probe(),
                "tick_active": self.tick.active(),
                "metrics_active": self.metrics_active(),
                "run_id": run_id,
            }),
        }
    }

    /// stop：SIGTERM → 超时 SIGKILL，返回最后一个 `last_exit`。
    pub fn stop(&self, graceful: bool, timeout: Duration) -> Option<LastExit> {
        self.stop_selected(None, graceful, timeout)
            .and_then(|outcome| outcome.last_exit)
    }

    /// 停指定 shard（`None` = 全部）。`last_exit` 只在全部停掉时写入。
    pub fn stop_selected(
        &self,
        selected: Option<&[String]>,
        _graceful: bool,
        timeout: Duration,
    ) -> Option<StopOutcome> {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let mut instance = guard.take()?;
        let mut stopping = Vec::new();
        let mut keep = Vec::new();
        match selected {
            None => stopping = instance.runs,
            Some(names) => {
                for run in instance.runs.drain(..) {
                    if names.iter().any(|name| name == &run.shard) {
                        stopping.push(run);
                    } else {
                        keep.push(run);
                    }
                }
            }
        }
        let all_stopped = keep.is_empty();
        if !all_stopped {
            instance.runs = keep;
            *guard = Some(instance);
        }
        drop(guard);
        if stopping.is_empty() {
            return Some(StopOutcome {
                stopped: Vec::new(),
                last_exit: None,
            });
        }
        if all_stopped {
            self.tick.set_active(false);
            self.stop_metrics();
        }

        let mut remaining = stopping;
        let mut processes: Vec<&mut Child> =
            remaining.iter_mut().map(|run| &mut run.child).collect();
        // 无论 graceful 与否都先 SIGTERM run：run 会转发 SIGTERM 并清理 FIFO；
        // 直接 SIGKILL run 会留下专服孤儿。超时后 stop_children 再 SIGKILL。
        let statuses = crate::run::stop_children(&mut processes, true, timeout);
        drop(processes);
        let mut stopped = Vec::new();
        let mut last: Option<(RunChild, Option<ExitStatus>)> = None;
        for (mut run, status) in remaining.drain(..).zip(statuses) {
            run.finish();
            stopped.push(run.shard.clone());
            last = Some((run, status));
        }

        let mut last_exit = None;
        if all_stopped && let Some((run, status)) = last {
            self.record_run_exit(&run, status, "stopped");
            last_exit = self
                .last_exit
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
        }
        Some(StopOutcome { stopped, last_exit })
    }

    fn record_run_exit(&self, run: &RunChild, status: Option<ExitStatus>, reason: &str) {
        let (code, signal) = match run.run_exit() {
            Some(code) => (Some(code), None),
            None => match run.shard_exit() {
                Some(exit) => (exit.code, exit.signal),
                None => match status {
                    Some(status) => (status.code(), status.signal()),
                    None => (None, None),
                },
            },
        };
        *self.last_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastExit {
            shard: run.shard.clone(),
            code,
            signal,
            at: unix_now_secs(),
            reason: reason.to_string(),
        });
    }

    /// 启动阶段 run 提前退出：只记录 `last_exit`，实例不安装。
    pub fn record_start_failure(
        &self,
        shard: &str,
        code: Option<i32>,
        signal: Option<i32>,
        reason: &str,
    ) {
        *self.last_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastExit {
            shard: shard.to_string(),
            code,
            signal,
            at: unix_now_secs(),
            reason: reason.to_string(),
        });
    }

    pub fn push_sample(&self, generation: u64, sample: Sample) {
        let mut ring = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        if !self.metrics_generation_matches(generation) {
            return;
        }
        ring.samples.push_back(sample);
        while ring.samples.len() > self.history {
            ring.samples.pop_front();
        }
    }

    /// 最近 `window_s` 秒内的采样（窗口不改变环形缓冲容量）。
    pub fn metrics_window(&self, window_s: u64) -> Vec<Sample> {
        self.metrics_window_at(window_s, unix_now_secs())
    }

    /// `metrics_window` 的可注入时钟版本：采集停止后以最新样本为锚点冻结窗口，
    /// 避免停服期间 cutoff 继续随真实时间前移而丢掉旧样本。
    fn metrics_window_at(&self, window_s: u64, now: u64) -> Vec<Sample> {
        let ring = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        let anchor = if self.metrics_active() {
            now
        } else {
            ring.samples.back().map_or(now, |sample| sample.t)
        };
        let cutoff = anchor.saturating_sub(window_s);
        ring.samples
            .iter()
            .filter(|sample| sample.t >= cutoff)
            .cloned()
            .collect()
    }

    /// 退出时清理受控子进程。
    pub fn shutdown(&self) {
        let _lifecycle = self.lifecycle();
        let _ = self.stop(true, Duration::from_secs(3));
    }

    /// 日志文件路径：`<lib>/DSTJIT_<cluster>_<shard>.log`。
    pub fn log_path(&self, cluster: &str, shard: &str) -> PathBuf {
        crate::util::ServerPaths::new(&self.dir)
            .lib
            .join(format!("DSTJIT_{cluster}_{shard}.log"))
    }
}

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp() -> Temp {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("dstjit-state-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Temp(path)
    }

    fn state() -> (Temp, ConsoleState) {
        let temp = temp();
        let scheduler = crate::serve::scheduler::Scheduler::load(temp.0.clone());
        let state = ConsoleState::new(
            temp.0.clone(),
            scheduler,
            temp.0.clone(),
            None,
            None,
            16,
            false,
            16,
            1,
        );
        (temp, state)
    }

    fn sample(t: u64) -> Sample {
        Sample {
            t,
            cpu_pct: 0.0,
            rss_kb: 0,
            shards: Vec::new(),
        }
    }

    fn times(samples: &[Sample]) -> Vec<u64> {
        samples.iter().map(|sample| sample.t).collect()
    }

    #[test]
    fn window_freezes_on_last_sample_when_metrics_inactive() {
        let (_temp, state) = state();
        let generation = state.start_metrics();
        for t in [1_000, 1_040, 1_050] {
            state.push_sample(generation, sample(t));
        }
        state.stop_metrics();

        // 停采后窗口锚定在最新样本 1050：cutoff 固定为 1020，与请求时刻无关。
        let first = state.metrics_window_at(30, 5_000);
        let later = state.metrics_window_at(30, 6_000);
        let much_later = state.metrics_window_at(30, 86_400);
        assert_eq!(times(&first), vec![1_040, 1_050]);
        assert_eq!(times(&later), times(&first));
        assert_eq!(times(&much_later), times(&first));
    }

    #[test]
    fn window_slides_with_now_while_metrics_active() {
        let (_temp, state) = state();
        let generation = state.start_metrics();
        for t in [1_000, 1_040, 1_050] {
            state.push_sample(generation, sample(t));
        }

        assert_eq!(
            times(&state.metrics_window_at(20, 1_050)),
            vec![1_040, 1_050]
        );
        assert_eq!(
            times(&state.metrics_window_at(20, 1_060)),
            vec![1_040, 1_050]
        );
        assert_eq!(times(&state.metrics_window_at(20, 1_070)), vec![1_050]);
        assert!(state.metrics_window_at(20, 1_080).is_empty());
    }
}
