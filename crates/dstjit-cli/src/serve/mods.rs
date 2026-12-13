//! 模组 API：复用 15c 的 `<install>/mods/` + 各 shard `modoverrides.lua` 实现。
//!
//! 下载走 `dstjit mod add <id> --json` 子进程（与 CLI 同一个二进制），控制台只做
//! 异步 job 封装，不直接调用 crate 内的下载实现。

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::cluster;
use crate::mod_cmd;
use crate::serve::error::ApiError;
use crate::serve::mod_icons;
use crate::serve::state::{AppState, unix_now_secs};

const OUTPUT_TAIL: usize = 50;
const PENDING: &str = "pending";
const RUNNING: &str = "running";
const SUCCEEDED: &str = "succeeded";
const FAILED: &str = "failed";

pub fn list(state: &AppState) -> Result<Value, ApiError> {
    let mods_dir = state.dir.join("mods");
    let cluster = state.resolve_cluster(None).ok();
    let mut ids = mod_cmd::list_modids(&mods_dir)?;
    for id in mod_cmd::setup_ids(&mods_dir) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.sort();
    let mods: Vec<Value> = ids
        .iter()
        .map(|id| {
            with_icon(
                mod_cmd::mod_record(&mods_dir, id, cluster.as_ref()),
                &mods_dir,
                id,
            )
        })
        .collect();
    Ok(json!({ "mods": mods }))
}

/// `POST /api/mods/add`：立即返回 job id，下载在后台线程里跑。
pub fn start_add(state: &AppState, body: &Value) -> Result<String, ApiError> {
    let raw_id = match body.get("id") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => return Err(ApiError::bad_request("缺少 mod id（字符串）")),
    };
    let id = mod_cmd::parse_modid(&raw_id)?;
    let enable = body.get("enable").and_then(Value::as_bool).unwrap_or(false);
    let shard_selector = body.get("shard").and_then(Value::as_str).unwrap_or("all");

    let mut args = vec![
        "mod".to_string(),
        "add".to_string(),
        id.clone(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--json".to_string(),
    ];
    if enable {
        let cluster = state.resolve_cluster(None)?;
        cluster::select_shards(&cluster, Some(shard_selector))?;
        args.extend([
            "--cluster".to_string(),
            cluster.root.to_string_lossy().into_owned(),
            "--enable".to_string(),
            "--shard".to_string(),
            shard_selector.to_string(),
        ]);
    }
    Ok(state.mod_jobs.start(id, args))
}

/// `GET /api/mods/jobs/{job}`。
pub fn job(state: &AppState, job: &str) -> Result<Value, ApiError> {
    state
        .mod_jobs
        .get(job)
        .ok_or_else(|| ApiError::not_found(format!("下载任务不存在: {job}")))
}

/// 控制台调用的 CLI：优先 `DSTJIT_BIN`（测试/诊断），其次 serve 自身可执行文件，
/// 最后退回 PATH 里的 `dstjit`。
pub(crate) fn dstjit_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("DSTJIT_BIN")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    if let Ok(exe) = std::fs::read_link("/proc/self/exe") {
        return exe;
    }
    if let Ok(exe) = std::env::current_exe() {
        return exe;
    }
    PathBuf::from("dstjit")
}

#[derive(Clone, Default)]
pub struct ModJobs {
    inner: Arc<Mutex<JobsInner>>,
}

#[derive(Default)]
struct JobsInner {
    next: u64,
    /// 进行中的 modid → job id（同一 mod 重复提交复用）。
    active: HashMap<String, String>,
    jobs: HashMap<String, ModJob>,
}

struct ModJob {
    job: String,
    id: String,
    state: &'static str,
    started_at: u64,
    ended_at: Option<u64>,
    output: VecDeque<String>,
    error: Option<String>,
}

impl ModJob {
    fn to_json(&self) -> Value {
        json!({
            "job": self.job,
            "id": self.id,
            "state": self.state,
            "started_at": self.started_at,
            "ended_at": self.ended_at,
            "output_tail": self.output.iter().cloned().collect::<Vec<_>>(),
            "error": self.error,
        })
    }
}

impl ModJobs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&self, id: String, args: Vec<String>) -> String {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = inner.active.get(&id)
            && let Some(job) = inner.jobs.get(existing)
            && (job.state == PENDING || job.state == RUNNING)
        {
            return existing.clone();
        }
        inner.next += 1;
        let job_id = format!("job-{}", inner.next);
        inner.active.insert(id.clone(), job_id.clone());
        inner.jobs.insert(
            job_id.clone(),
            ModJob {
                job: job_id.clone(),
                id,
                state: PENDING,
                started_at: unix_now_secs(),
                ended_at: None,
                output: VecDeque::new(),
                error: None,
            },
        );
        drop(inner);

        let thread_jobs = self.clone();
        let thread_id = job_id.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("mod-download-{job_id}"))
            .spawn(move || thread_jobs.run(thread_id, args));
        if let Err(e) = spawned {
            self.finish(&job_id, FAILED, Some(format!("无法启动下载线程: {e}")));
        }
        job_id
    }

    fn run(&self, job: String, args: Vec<String>) {
        self.set_state(&job, RUNNING);
        let bin = dstjit_bin();
        let output = match Command::new(&bin).args(&args).output() {
            Ok(output) => output,
            Err(e) => {
                self.finish(
                    &job,
                    FAILED,
                    Some(format!("无法启动 dstjit（{}）: {e}", bin.display())),
                );
                return;
            }
        };

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let lines: Vec<String> = stdout
            .lines()
            .chain(stderr.lines())
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        self.append_output(&job, &lines);

        if !output.status.success() {
            let detail = lines
                .iter()
                .rev()
                .find(|line| !line.is_empty())
                .map(|line| line.trim_start_matches("dstjit:").trim().to_string())
                .filter(|line| !line.is_empty())
                .unwrap_or_else(|| format!("dstjit mod add 退出码 {:?}", output.status.code()));
            self.finish(&job, FAILED, Some(detail));
            return;
        }

        match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(value) => {
                if value.get("installed").and_then(Value::as_bool) == Some(false) {
                    self.finish(
                        &job,
                        FAILED,
                        Some("steamcmd 不存在或不可执行，未完成下载".to_string()),
                    );
                } else {
                    self.finish(&job, SUCCEEDED, None);
                }
            }
            Err(e) => self.finish(
                &job,
                FAILED,
                Some(format!("dstjit mod add --json 输出无法解析: {e}")),
            ),
        }
    }

    pub fn get(&self, job: &str) -> Option<Value> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.jobs.get(job).map(ModJob::to_json)
    }

    fn set_state(&self, job: &str, state: &'static str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = inner.jobs.get_mut(job) {
            record.state = state;
        }
    }

    fn append_output(&self, job: &str, lines: &[String]) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = inner.jobs.get_mut(job) {
            for line in lines {
                record.output.push_back(line.clone());
                while record.output.len() > OUTPUT_TAIL {
                    record.output.pop_front();
                }
            }
        }
    }

    fn finish(&self, job: &str, state: &'static str, error: Option<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = if let Some(record) = inner.jobs.get_mut(job) {
            record.state = state;
            record.ended_at = Some(unix_now_secs());
            record.error = error;
            Some(record.id.clone())
        } else {
            None
        };
        if let Some(id) = id
            && inner.active.get(&id).is_some_and(|active| active == job)
        {
            inner.active.remove(&id);
        }
    }
}

fn with_icon(mut record: Value, mods_dir: &Path, id: &str) -> Value {
    if let Some(object) = record.as_object_mut() {
        object.insert("icon_url".into(), json!(mod_icons::icon_url(mods_dir, id)));
    }
    record
}

pub fn delete(
    state: &AppState,
    id: &str,
    query: &HashMap<String, String>,
) -> Result<Value, ApiError> {
    let id = mod_cmd::parse_modid(id)?;
    let purge = query
        .get("purge_overrides")
        .is_some_and(|value| value == "true" || value == "1");
    let shard_selector = query.get("shard").map(String::as_str).unwrap_or("all");
    let mods_dir = state.dir.join("mods");
    let mod_dir = mods_dir.join(&id);
    let targets = if purge {
        let cluster = state.resolve_cluster(None)?;
        Some(
            cluster::select_shards(&cluster, Some(shard_selector))?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    let had_setup = mod_cmd::setup_ids(&mods_dir)
        .iter()
        .any(|known| known == &id);
    let mut removed = false;
    if mod_dir.exists() {
        fs::remove_dir_all(&mod_dir)
            .map_err(|e| ApiError::internal(format!("删除 {} 失败: {e}", mod_dir.display())))?;
        removed = true;
    }
    mod_cmd::update_setup(&mods_dir, &id, false)?;
    removed = removed || had_setup;

    let mut purged = Vec::new();
    if let Some(targets) = targets {
        for shard in targets {
            mod_cmd::remove_override(&shard.dir, &id)?;
            purged.push(shard.name.clone());
        }
    }
    Ok(json!({
        "ok": true,
        "id": id,
        "removed": removed,
        "purged": purged,
    }))
}
