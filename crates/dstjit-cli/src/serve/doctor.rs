//! `GET /api/doctor`：起 `dstjit doctor --dir <server> --json` 子进程并做短 TTL 缓存。
//!
//! 缓存规则：TTL 内直接返回上次结果；`refresh=true` 跳过 TTL；
//! 同一时刻只跑一个子进程，等待中的请求合并到正在进行/刚完成的那次结果。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct DoctorCache {
    ttl: Duration,
    inner: Mutex<CacheInner>,
}

#[derive(Default)]
struct CacheInner {
    last: Option<CachedDoctor>,
}

struct CachedDoctor {
    completed: Instant,
    body: Value,
}

impl DoctorCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            inner: Mutex::new(CacheInner::default()),
        }
    }

    /// 串行化 doctor 子进程；等待中的并发请求复用上一次结果。
    fn get_or_run(
        &self,
        refresh: bool,
        run: impl FnOnce() -> Result<Value, ApiError>,
    ) -> Result<Value, ApiError> {
        let arrival = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(last) = inner.last.as_ref() {
            // 等待锁期间已有一次子进程完成：并发的请求直接复用它（含 refresh）。
            if last.completed >= arrival {
                return Ok(last.body.clone());
            }
            if !refresh && !self.ttl.is_zero() && last.completed.elapsed() < self.ttl {
                return Ok(last.body.clone());
            }
        }
        let body = run()?;
        inner.last = Some(CachedDoctor {
            completed: Instant::now(),
            body: body.clone(),
        });
        Ok(body)
    }
}

pub fn value(state: &AppState, refresh: bool) -> Result<Value, ApiError> {
    let timeout = timeout();
    state.doctor_cache.get_or_run(refresh, || {
        let args = vec![
            "doctor".to_string(),
            "--dir".to_string(),
            state.dir.to_string_lossy().into_owned(),
            "--json".to_string(),
        ];
        let run = cli::run_with_timeout(&args, timeout)?;
        let raw_exit = run.code.unwrap_or(-1);
        let stderr_tail = run.stderr_tail();
        let parsed = run.json()?;
        let ok = parsed
            .get("ok")
            .and_then(Value::as_bool)
            .ok_or_else(|| ApiError::internal("dstjit doctor --json 缺少 ok 布尔值"))?;
        let checks = parsed
            .get("checks")
            .and_then(Value::as_array)
            .ok_or_else(|| ApiError::internal("dstjit doctor --json 缺少 checks 数组"))?;
        let summary = parsed
            .get("summary")
            .and_then(Value::as_object)
            .ok_or_else(|| ApiError::internal("dstjit doctor --json 缺少 summary 对象"))?;
        let mut body = json!({
            "ok": ok,
            "checks": checks,
            "summary": summary,
            "raw_exit": raw_exit,
        });
        if !stderr_tail.is_empty()
            && let Some(object) = body.as_object_mut()
        {
            object.insert("stderr_tail".into(), json!(stderr_tail));
        }
        Ok(body)
    })
}

fn timeout() -> Duration {
    std::env::var("DSTJIT_DOCTOR_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_TIMEOUT)
}
