//! `GET /api/install`：起 `dstjit status --dir <server> --json` 子进程并做 5s 短 TTL 缓存。
//!
//! 缓存规则与 `/api/doctor` 相同：TTL 内直接返回上次结果，`refresh=1` 跳过 TTL；
//! 同一时刻只跑一个子进程，等待中的请求合并到正在进行/刚完成的那次结果。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

const TIMEOUT: Duration = Duration::from_secs(5);
const TTL: Duration = Duration::from_secs(5);

pub struct InstallCache {
    inner: Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    last: Option<CachedInstall>,
}

struct CachedInstall {
    completed: Instant,
    body: Value,
}

impl InstallCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(CacheInner::default()),
        }
    }

    /// 串行化安装状态子进程；等待中的并发请求复用上一次结果。
    fn get_or_run(
        &self,
        refresh: bool,
        run: impl FnOnce() -> Result<Value, ApiError>,
    ) -> Result<Value, ApiError> {
        let arrival = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(last) = inner.last.as_ref() {
            // 等待锁期间已有一次子进程完成：并发的请求直接复用它（含 refresh）。
            if last.completed >= arrival || (!refresh && last.completed.elapsed() < TTL) {
                return Ok(last.body.clone());
            }
        }
        let body = run()?;
        inner.last = Some(CachedInstall {
            completed: Instant::now(),
            body: body.clone(),
        });
        Ok(body)
    }
}

pub fn value(state: &AppState, refresh: bool) -> Result<Value, ApiError> {
    state.install_cache.get_or_run(refresh, || {
        let args = vec![
            "status".to_string(),
            "--dir".to_string(),
            state.dir.to_string_lossy().into_owned(),
            "--json".to_string(),
        ];
        let run = cli::run_with_timeout(&args, TIMEOUT)?;
        if !run.success {
            return Err(run.failure("dstjit status"));
        }
        let parsed = run.json()?;
        let mut body = match parsed {
            Value::Object(map) => map,
            _ => return Err(ApiError::internal("dstjit status --json 顶层不是对象")),
        };
        body.insert("ok".into(), json!(true));
        Ok(Value::Object(body))
    })
}
