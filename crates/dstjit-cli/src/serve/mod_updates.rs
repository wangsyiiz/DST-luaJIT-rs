//! `GET /api/saves/{cluster}/mod-updates`：起 `dstjit mod check-updates --json` 子进程。
//!
//! 内存缓存 TTL = 3600 秒；`refresh=1` 绕过 TTL；队列里 update/download 成功时整表失效，
//! 让下一次查询重新问 CLI/Steam 拿到最新状态。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::saves;
use crate::serve::state::AppState;

const CACHE_TTL: Duration = Duration::from_secs(3600);
const CLI_TIMEOUT: Duration = Duration::from_secs(30);

pub struct ModUpdatesCache {
    ttl: Duration,
    inner: Mutex<HashMap<String, CachedEntry>>,
}

struct CachedEntry {
    completed: Instant,
    body: Value,
}

impl ModUpdatesCache {
    pub fn new() -> Self {
        Self {
            ttl: CACHE_TTL,
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub fn invalidate_all(&self) {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    fn get_or_run(
        &self,
        cluster: &str,
        refresh: bool,
        run: impl FnOnce() -> Result<Value, ApiError>,
    ) -> Result<Value, ApiError> {
        let arrival = Instant::now();
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(last) = inner.get(cluster) {
            // 等锁期间已有一次子进程完成：并发的请求直接复用它（含 refresh）。
            if last.completed >= arrival
                || (!refresh && !self.ttl.is_zero() && last.completed.elapsed() < self.ttl)
            {
                return Ok(last.body.clone());
            }
        }
        let body = run()?;
        inner.insert(
            cluster.to_string(),
            CachedEntry {
                completed: Instant::now(),
                body: body.clone(),
            },
        );
        Ok(body)
    }
}

pub fn value(state: &AppState, cluster: &str, refresh: bool) -> Result<Value, ApiError> {
    let cluster_dir = saves::save_dir(state, cluster)?;
    state.mod_updates.get_or_run(cluster, refresh, || {
        let args = vec![
            "mod".to_string(),
            "check-updates".to_string(),
            "--dir".to_string(),
            state.dir.to_string_lossy().into_owned(),
            "--cluster".to_string(),
            cluster_dir.to_string_lossy().into_owned(),
            "--json".to_string(),
        ];
        let run = cli::run_with_timeout(&args, CLI_TIMEOUT)?;
        if !run.success {
            return Err(run.failure("dstjit mod check-updates"));
        }
        let body = run.json()?;
        if !body.get("mods").is_some_and(Value::is_array) {
            return Err(ApiError::internal(
                "dstjit mod check-updates --json 缺少 mods 数组",
            ));
        }
        Ok(body)
    })
}
