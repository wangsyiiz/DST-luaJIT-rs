//! 模组下载/更新队列：serve 侧的事务器。
//!
//! 每个任务仍以 `dstjit mod add|update <id> --json-events` 子进程执行；
//! 这里只负责排队、去重、并发、重试、超时与持久化，不重复实现下载本身。

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Notify;

use dstjit_host::config::ModsQueueConfig;

use crate::serve::error::ApiError;
use crate::serve::mod_updates::ModUpdatesCache;
use crate::serve::mods::{self, dstjit_bin};
use crate::serve::state::{AppState, unix_now_secs};
use crate::util::ServerPaths;

const RECENT_LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Download,
    Update,
}

impl Action {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "download" => Some(Self::Download),
            "update" => Some(Self::Update),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Download => "download",
            Self::Update => "update",
        }
    }
}

#[derive(Clone, Debug)]
struct Task {
    id: String,
    action: Action,
    attempts: u32,
}

struct Running {
    seq: u64,
    id: String,
    action: Action,
    percent: Option<f64>,
    started_at: u64,
    last_progress_at: u64,
    deadline: Option<u64>,
}

struct Recent {
    id: String,
    action: Action,
    state: &'static str,
    error: Option<String>,
    ended_at: u64,
}

#[derive(Default)]
struct QueueState {
    seq: u64,
    pending: VecDeque<Task>,
    running: Vec<Running>,
    recent: VecDeque<Recent>,
    done: u64,
    failed: u64,
}

pub struct ModQueue {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    persist_path: PathBuf,
    config: ModsQueueConfig,
    mod_updates: Arc<ModUpdatesCache>,
    state: Mutex<QueueState>,
    notify: Notify,
}

impl ModQueue {
    pub fn new(dir: &Path, mod_updates: Arc<ModUpdatesCache>) -> Self {
        let lib = ServerPaths::new(dir).lib;
        let config = dstjit_host::config::load_path(&lib.join("dstjit.json"))
            .config
            .mods_queue;
        let persist_path = lib.join("modqueue.json");
        let mut state = QueueState::default();
        if config.persist {
            load_persisted(&persist_path, &mut state);
        }
        Self {
            inner: Arc::new(Inner {
                dir: dir.to_path_buf(),
                persist_path,
                config,
                mod_updates,
                state: Mutex::new(state),
                notify: Notify::new(),
            }),
        }
    }

    pub fn spawn_loop(self: &Arc<Self>) {
        let queue = self.clone();
        tokio::spawn(async move { queue.dispatch_loop().await });
    }

    pub fn enqueue(&self, action: Action, ids: Vec<String>) -> (usize, usize) {
        let mut state = self.state();
        let mut queued = 0;
        for id in ids {
            if state.running.iter().any(|running| running.id == id)
                || state.pending.iter().any(|task| task.id == id)
            {
                continue;
            }
            state.pending.push_back(Task {
                id,
                action,
                attempts: 0,
            });
            queued += 1;
        }
        let pending = state.pending.len();
        persist(&self.inner, &state);
        drop(state);
        if queued > 0 {
            self.inner.notify.notify_one();
        }
        (queued, pending)
    }

    pub fn cancel(&self, id: &str) -> bool {
        let mut state = self.state();
        let before = state.pending.len();
        state.pending.retain(|task| task.id != id);
        let cancelled = state.pending.len() != before;
        persist(&self.inner, &state);
        cancelled
    }

    pub fn clear(&self) -> usize {
        let mut state = self.state();
        let cleared = state.pending.len();
        state.pending.clear();
        persist(&self.inner, &state);
        cleared
    }

    pub fn snapshot(&self) -> Value {
        let state = self.state();
        let running = state.running.first().map(|running| {
            json!({
                "id": running.id,
                "action": running.action.as_str(),
                "percent": running.percent,
                "started_at": running.started_at,
                "last_progress_at": running.last_progress_at,
                "deadline": running.deadline,
            })
        });
        let pending: Vec<Value> = state
            .pending
            .iter()
            .map(|task| json!({ "id": task.id, "action": task.action.as_str() }))
            .collect();
        let recent: Vec<Value> = state
            .recent
            .iter()
            .rev()
            .map(|recent| {
                json!({
                    "id": recent.id,
                    "action": recent.action.as_str(),
                    "state": recent.state,
                    "error": recent.error,
                    "ended_at": recent.ended_at,
                })
            })
            .collect();
        json!({
            "running": running,
            "pending": pending,
            "recent": recent,
            "stats": { "done": state.done, "failed": state.failed },
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    async fn dispatch_loop(self: Arc<Self>) {
        loop {
            let mut started = false;
            {
                let mut state = self.state();
                while state.running.len() < self.inner.config.max_parallel as usize {
                    let task = match self.inner.config.order.as_str() {
                        "lifo" => state.pending.pop_back(),
                        _ => state.pending.pop_front(),
                    };
                    let Some(task) = task else {
                        break;
                    };
                    state.seq += 1;
                    let seq = state.seq;
                    let now = unix_now_secs();
                    let deadline = (self.inner.config.max_duration_s > 0)
                        .then(|| now.saturating_add(self.inner.config.max_duration_s));
                    state.running.push(Running {
                        seq,
                        id: task.id.clone(),
                        action: task.action,
                        percent: None,
                        started_at: now,
                        last_progress_at: now,
                        deadline,
                    });
                    started = true;
                    let queue = self.clone();
                    tokio::spawn(async move { queue.run_task(task, seq).await });
                }
                persist(&self.inner, &state);
            }
            if started {
                continue;
            }
            self.inner.notify.notified().await;
        }
    }

    async fn run_task(self: Arc<Self>, task: Task, seq: u64) {
        let (bin, subcommand) = (
            dstjit_bin(),
            if task.action == Action::Update && self.inner.config.validate_on_update {
                "update"
            } else {
                "add"
            },
        );
        let args = vec![
            "mod".to_string(),
            subcommand.to_string(),
            task.id.clone(),
            "--dir".to_string(),
            self.inner.dir.to_string_lossy().into_owned(),
            "--json-events".to_string(),
        ];

        let outcome = self.execute(&bin, &args, seq).await;
        let mut state = self.state();
        state.running.retain(|running| running.seq != seq);
        let ended_at = unix_now_secs();
        match outcome {
            Ok(()) => {
                // 更新/下载成功后立刻失效 mod-updates 缓存，避免下一次查询仍显示可更新。
                self.inner.mod_updates.invalidate_all();
                state.recent.push_back(Recent {
                    id: task.id.clone(),
                    action: task.action,
                    state: "succeeded",
                    error: None,
                    ended_at,
                });
                state.done += 1;
            }
            Err(error) => {
                if task.attempts < self.inner.config.retry {
                    let mut retry = task.clone();
                    retry.attempts += 1;
                    // 重试项排到队尾，不堵住后面的任务。
                    state.pending.push_back(retry);
                } else {
                    state.recent.push_back(Recent {
                        id: task.id.clone(),
                        action: task.action,
                        state: "failed",
                        error: Some(error),
                        ended_at,
                    });
                    state.failed += 1;
                    if !self.inner.config.keep_failed_staging {
                        drop(state);
                        cleanup_staging(&self.inner.dir, &task.id);
                        state = self.state();
                    }
                }
            }
        }
        while state.recent.len() > RECENT_LIMIT {
            state.recent.pop_front();
        }
        persist(&self.inner, &state);
        drop(state);
        self.inner.notify.notify_one();
    }

    async fn execute(&self, bin: &Path, args: &[String], seq: u64) -> Result<(), String> {
        let mut command = Command::new(bin);
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| format!("无法启动 dstjit（{}）: {error}", bin.display()))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
        let stderr_handle = child.stderr.take().map(|stderr| {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut tail = tail.lock().unwrap_or_else(|error| error.into_inner());
                    tail.push_back(line);
                    while tail.len() > 20 {
                        tail.pop_front();
                    }
                }
            })
        });

        let idle_timeout = Duration::from_secs(self.inner.config.idle_timeout_s.max(1));
        let max_duration = (self.inner.config.max_duration_s > 0)
            .then(|| Duration::from_secs(self.inner.config.max_duration_s));
        let started = Instant::now();
        let mut last_activity = Instant::now();
        let mut event_error: Option<String> = None;
        let mut read_error: Option<String> = None;
        let mut timeout_reason: Option<String> = None;

        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            loop {
                let now = Instant::now();
                let idle_left = idle_timeout.saturating_sub(now.duration_since(last_activity));
                let total_left =
                    max_duration.map(|limit| limit.saturating_sub(now.duration_since(started)));
                let wait = total_left.map_or(idle_left, |left| left.min(idle_left));
                if wait.is_zero() {
                    timeout_reason = Some(if total_left.is_some_and(|left| left.is_zero()) {
                        format!("总时长超过 {}s", self.inner.config.max_duration_s)
                    } else {
                        format!("超过 {}s 没有新进度事件", self.inner.config.idle_timeout_s)
                    });
                    break;
                }
                match tokio::time::timeout(wait, lines.next_line()).await {
                    Ok(Ok(Some(line))) => {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        let Ok(event) = serde_json::from_str::<Value>(line) else {
                            continue;
                        };
                        let kind = event.get("event").and_then(Value::as_str).unwrap_or("");
                        if matches!(kind, "start" | "progress" | "staged" | "done") {
                            last_activity = Instant::now();
                            self.update_running(seq, &event);
                        }
                        if kind == "error" {
                            event_error = Some(
                                event
                                    .get("error")
                                    .and_then(Value::as_str)
                                    .unwrap_or("dstjit mod 报告错误")
                                    .to_string(),
                            );
                        }
                    }
                    Ok(Ok(None)) => break,
                    Ok(Err(error)) => {
                        read_error = Some(format!("读取 dstjit 输出失败: {error}"));
                        break;
                    }
                    Err(_) => {
                        let total_expired = max_duration
                            .is_some_and(|limit| Instant::now().duration_since(started) >= limit);
                        timeout_reason = Some(if total_expired {
                            format!("总时长超过 {}s", self.inner.config.max_duration_s)
                        } else {
                            format!("超过 {}s 没有新进度事件", self.inner.config.idle_timeout_s)
                        });
                        break;
                    }
                }
            }
        }

        if timeout_reason.is_some() {
            let _ = child.start_kill();
        }
        let status = child
            .wait()
            .await
            .map_err(|error| format!("等待 dstjit 退出失败: {error}"))?;
        if let Some(mut handle) = stderr_handle {
            // 子进程被杀后，孙进程可能仍持有 stderr 管道；不能让收尾无限等待。
            if tokio::time::timeout(Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
        let tail = stderr_tail
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .rev()
            .take(3)
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ");

        if let Some(reason) = timeout_reason {
            return Err(if tail.is_empty() {
                reason
            } else {
                format!("{reason}: {tail}")
            });
        }
        if let Some(error) = event_error {
            return Err(error);
        }
        if let Some(error) = read_error {
            return Err(error);
        }
        if !status.success() {
            let detail = if tail.is_empty() {
                format!("dstjit mod 退出码 {:?}", status.code())
            } else {
                tail
            };
            return Err(detail);
        }
        Ok(())
    }

    fn update_running(&self, seq: u64, event: &Value) {
        let mut state = self.state();
        let Some(running) = state.running.iter_mut().find(|running| running.seq == seq) else {
            return;
        };
        if event.get("event").and_then(Value::as_str) == Some("progress") {
            running.percent = event.get("percent").and_then(Value::as_f64);
        }
        running.last_progress_at = unix_now_secs();
    }
}

fn persist(inner: &Inner, state: &QueueState) {
    if !inner.config.persist {
        return;
    }
    let pending: Vec<Value> = state
        .pending
        .iter()
        .map(|task| {
            json!({
                "id": task.id,
                "action": task.action.as_str(),
                "attempts": task.attempts,
            })
        })
        .collect();
    let recent: Vec<Value> = state
        .recent
        .iter()
        .map(|recent| {
            json!({
                "id": recent.id,
                "action": recent.action.as_str(),
                "state": recent.state,
                "error": recent.error,
                "ended_at": recent.ended_at,
            })
        })
        .collect();
    let text = json!({
        "pending": pending,
        "recent": recent,
        "stats": { "done": state.done, "failed": state.failed },
    })
    .to_string();
    if let Some(parent) = inner.persist_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&inner.persist_path, format!("{text}\n"));
}

fn load_persisted(path: &Path, state: &mut QueueState) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    if let Some(pending) = value.get("pending").and_then(Value::as_array) {
        for item in pending {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(action) = item
                .get("action")
                .and_then(Value::as_str)
                .and_then(Action::parse)
            else {
                continue;
            };
            let attempts = item.get("attempts").and_then(Value::as_u64).unwrap_or(0) as u32;
            state.pending.push_back(Task {
                id: id.to_string(),
                action,
                attempts,
            });
        }
    }
}

fn cleanup_staging(dir: &Path, id: &str) {
    let mods = dir.join("mods");
    let Ok(entries) = fs::read_dir(&mods) else {
        return;
    };
    let download_prefix = format!(".download-{id}-");
    let staging_prefix = format!(".staging-{id}-");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&download_prefix) || name.starts_with(&staging_prefix) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub fn enqueue_request(state: &AppState, body: &Value) -> Result<Value, ApiError> {
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .and_then(Action::parse)
        .ok_or_else(|| ApiError::bad_request("action 只能是 download|update"))?;
    let all = body.get("all").and_then(Value::as_bool).unwrap_or(false);
    let ids = if all {
        let value = mods::list(state)?;
        value
            .get("mods")
            .and_then(Value::as_array)
            .map(|mods| {
                mods.iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    } else {
        let items = body
            .get("ids")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::bad_request("缺少 ids 数组或 all:true"))?;
        let mut ids = Vec::with_capacity(items.len());
        for item in items {
            let raw = match item {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                _ => return Err(ApiError::bad_request("ids 必须是字符串或数字")),
            };
            ids.push(crate::mod_cmd::parse_modid(&raw)?);
        }
        ids
    };
    let (queued, pending) = state.queue.enqueue(action, ids);
    Ok(json!({ "queued": queued, "pending": pending }))
}

pub fn cancel_request(state: &AppState, id: &str) -> Result<Value, ApiError> {
    let id = crate::mod_cmd::parse_modid(id)?;
    let cancelled = state.queue.cancel(&id);
    Ok(json!({ "ok": true, "id": id, "cancelled": cancelled }))
}

pub fn clear_request(state: &AppState) -> Value {
    let cleared = state.queue.clear();
    json!({ "ok": true, "cleared": cleared })
}
