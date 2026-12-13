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
use crate::serve::mods::ModJobs;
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
    /// serve 进程启动时刻。
    pub started: Instant,
    /// start/stop 串行化：同一时刻只允许一个受控实例。
    pub lifecycle: Mutex<()>,
    instance: Mutex<Option<Instance>>,
    last_exit: Mutex<Option<LastExit>>,
    last_vm: Mutex<Option<String>>,
    last_cluster: Mutex<Option<String>>,
    metrics: Mutex<MetricsRing>,
    /// 连续无 `/api/metrics` 请求多久后停止采样；0 表示不自动停止。
    metrics_idle: Duration,
    metrics_active: AtomicBool,
    metrics_generation: AtomicU64,
    metrics_last_request: Mutex<Instant>,
}

pub struct Instance {
    pub vm: String,
    pub cluster_name: String,
    pub started_unix: u64,
    pub children: Vec<ShardChild>,
}

pub struct ShardChild {
    pub shard: String,
    pub pid: u32,
    pub child: Child,
    pub console_stop: Option<Arc<AtomicBool>>,
    pub console_thread: Option<JoinHandle<()>>,
    pub console_channel: Option<PathBuf>,
    pub console_owned: bool,
    pub console_inode: Option<u64>,
    pub console_owner: Option<PathBuf>,
    pub tick_stop: Option<Arc<AtomicBool>>,
    pub tick_thread: Option<JoinHandle<()>>,
}

impl ShardChild {
    /// 停止控制台转发线程并删除 FIFO（stop / 自然退出 / 启动失败共用）。
    pub fn cleanup_console(&mut self) {
        if let Some(stop) = self.console_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.console_thread.take() {
            let _ = handle.join();
        }
        if self.console_owned
            && let (Some(channel), Some(owner)) =
                (self.console_channel.take(), self.console_owner.take())
        {
            crate::run::remove_owned_channel(&channel, self.console_inode, &owner);
        } else {
            self.console_channel = None;
            self.console_owner = None;
        }
        if let Some(stop) = self.tick_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.tick_thread.take() {
            let _ = handle.join();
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
        metrics_idle_s: u64,
    ) -> Self {
        Self {
            dir,
            scheduler,
            mod_jobs: ModJobs::new(),
            saves_root,
            static_dir,
            advertise_ip,
            history: history.max(1),
            tick: TickStore::new(tick_probe, tick_history),
            started: Instant::now(),
            lifecycle: Mutex::new(()),
            instance: Mutex::new(None),
            last_exit: Mutex::new(None),
            last_vm: Mutex::new(None),
            last_cluster: Mutex::new(None),
            metrics: Mutex::new(MetricsRing {
                samples: VecDeque::with_capacity(history.max(1)),
            }),
            metrics_idle: Duration::from_secs(metrics_idle_s),
            metrics_active: AtomicBool::new(false),
            metrics_generation: AtomicU64::new(0),
            metrics_last_request: Mutex::new(Instant::now()),
        }
    }

    pub fn lifecycle(&self) -> MutexGuard<'_, ()> {
        self.lifecycle.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn uptime_s(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// 记录一次 `/api/metrics` 请求；若采样线程未运行，返回本次会话代号并启动。
    pub fn touch_metrics_request(&self) -> Option<u64> {
        *self
            .metrics_last_request
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        if self.metrics_active.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(self.metrics_generation.fetch_add(1, Ordering::SeqCst) + 1)
    }

    pub fn metrics_active(&self) -> bool {
        self.metrics_active.load(Ordering::SeqCst)
    }

    pub fn metrics_generation(&self) -> u64 {
        self.metrics_generation.load(Ordering::SeqCst)
    }

    pub fn metrics_idle_expired(&self) -> bool {
        !self.metrics_idle.is_zero()
            && self
                .metrics_last_request
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .elapsed()
                >= self.metrics_idle
    }

    /// 只允许当前会话把自己标记为空闲；新请求已经开启新会话时不动。
    pub fn stop_metrics_generation(&self, generation: u64) {
        if self.metrics_generation() == generation {
            self.metrics_active.store(false, Ordering::SeqCst);
        }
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

    pub fn install_instance(&self, instance: Instance) -> Result<(), Box<Instance>> {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Err(Box::new(instance));
        }
        self.set_last_meta(&instance.vm, &instance.cluster_name);
        *guard = Some(instance);
        Ok(())
    }

    /// 回收已退出的子进程，只剩空实例时清空。
    pub fn refresh(&self) {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let Some(instance) = guard.as_mut() else {
            return;
        };
        let mut exited = Vec::new();
        let mut index = 0;
        while index < instance.children.len() {
            match instance.children[index].child.try_wait() {
                Ok(Some(status)) => {
                    let mut child = instance.children.remove(index);
                    child.cleanup_console();
                    exited.push((child.shard, Some(status)));
                }
                Ok(None) => index += 1,
                Err(_) => {
                    let mut child = instance.children.remove(index);
                    child.cleanup_console();
                    exited.push((child.shard, None));
                }
            }
        }
        if instance.children.is_empty() {
            *guard = None;
        }
        drop(guard);
        for (shard, status) in exited {
            self.record_exit(&shard, status, "exited");
        }
    }

    /// 当前存活 shard → pid。会先回收已退出进程。
    pub fn live_pids(&self) -> Vec<(String, u32)> {
        self.refresh();
        let guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map(|instance| {
                instance
                    .children
                    .iter()
                    .map(|child| (child.shard.clone(), child.pid))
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
            .is_some_and(|instance| !instance.children.is_empty())
    }

    /// `GET /api/state` 的 JSON。
    pub fn state_json(&self) -> Value {
        self.refresh();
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
                for child in &instance.children {
                    pids.insert(child.shard.clone(), json!(child.pid));
                }
                json!({
                    "running": !instance.children.is_empty(),
                    "pids": pids,
                    "vm": instance.vm,
                    "cluster": instance.cluster_name,
                    "dir": self.dir.to_string_lossy(),
                    "uptime_s": unix_now_secs().saturating_sub(instance.started_unix),
                    "last_exit": last_exit,
                    "tick_probe": self.tick.enabled(),
                    "metrics_active": self.metrics_active(),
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
                "tick_probe": self.tick.enabled(),
                "metrics_active": self.metrics_active(),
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
        graceful: bool,
        timeout: Duration,
    ) -> Option<StopOutcome> {
        let mut guard = self.instance.lock().unwrap_or_else(|e| e.into_inner());
        let mut instance = guard.take()?;
        let mut stopping = Vec::new();
        let mut keep = Vec::new();
        match selected {
            None => stopping = instance.children,
            Some(names) => {
                for child in instance.children.drain(..) {
                    if names.iter().any(|name| name == &child.shard) {
                        stopping.push(child);
                    } else {
                        keep.push(child);
                    }
                }
            }
        }
        let all_stopped = keep.is_empty();
        if !all_stopped {
            instance.children = keep;
            *guard = Some(instance);
        }
        drop(guard);
        if stopping.is_empty() {
            return Some(StopOutcome {
                stopped: Vec::new(),
                last_exit: None,
            });
        }

        let mut remaining = stopping;
        let mut results: Vec<(String, ExitStatus)> = Vec::new();
        let mut processes: Vec<&mut Child> =
            remaining.iter_mut().map(|child| &mut child.child).collect();
        let statuses = crate::run::stop_children(&mut processes, graceful, timeout);
        drop(processes);
        for (child, status) in remaining.iter_mut().zip(statuses) {
            child.cleanup_console();
            if let Some(status) = status {
                results.push((child.shard.clone(), status));
            }
        }

        let stopped: Vec<String> = results.iter().map(|(shard, _)| shard.clone()).collect();
        let mut last_exit = None;
        if all_stopped {
            for (shard, status) in results {
                self.record_exit(&shard, Some(status), "stopped");
            }
            last_exit = self
                .last_exit
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
        }
        Some(StopOutcome { stopped, last_exit })
    }

    fn record_exit(&self, shard: &str, status: Option<ExitStatus>, reason: &str) {
        let (code, signal) = match status {
            Some(status) => (status.code(), status.signal()),
            None => (None, None),
        };
        *self.last_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastExit {
            shard: shard.to_string(),
            code,
            signal,
            at: unix_now_secs(),
            reason: reason.to_string(),
        });
    }

    pub fn push_sample(&self, sample: Sample) {
        let mut ring = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        ring.samples.push_back(sample);
        while ring.samples.len() > self.history {
            ring.samples.pop_front();
        }
    }

    /// 最近 `window_s` 秒内的采样（窗口不改变环形缓冲容量）。
    pub fn metrics_window(&self, window_s: u64) -> Vec<Sample> {
        let cutoff = unix_now_secs().saturating_sub(window_s);
        let ring = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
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
