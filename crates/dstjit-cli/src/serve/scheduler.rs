//! 定时任务（cron）：当前只有 `type=lua`，到点把脚本写进目标 shard 的 FIFO。
//!
//! 时间按**服务器本地时区**（`chrono::Local`）。执行成功仅表示命令已写入
//! stdin，不代表 Lua 脚本已在游戏里成功运行。

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, TimeZone};
use croner::Cron;
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::cluster;
use crate::cmd;
use crate::serve::db;
use crate::serve::cli;
use crate::serve::error::ApiError;
use crate::serve::state::AppState;
use crate::util::ServerPaths;

const MAX_NAME: usize = 100;
const MAX_SCRIPT: usize = 8 * 1024;
const MAX_COUNT: usize = 10;

pub struct Scheduler {
    dir: PathBuf,
    records: Mutex<Vec<Value>>,
    notify: Notify,
}

struct Execution {
    status: &'static str,
    error: Option<String>,
}

impl Scheduler {
    pub fn load(dir: PathBuf) -> Arc<Self> {
        if let Err(error) = db::init(&dir) {
            log::warn!("serve.sqlite3 init failed: {}", error.message);
        }
        let mut records = read_records(&dir);
        let now = Local::now();
        let mut changed = false;
        for record in &mut records {
            let enabled = record
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let kind = record.get("type").and_then(Value::as_str).unwrap_or("lua");
            let cron = record.get("cron").and_then(Value::as_str).unwrap_or("");
            if enabled && kind == "lua" {
                let current = record.get("next_run").and_then(Value::as_i64);
                if !current.is_some_and(|next| next > now.timestamp()) {
                    let next = compute_next(cron, now)
                        .ok()
                        .map_or(Value::Null, |t| json!(t));
                    record["next_run"] = next;
                    changed = true;
                }
            } else if record.get("next_run") != Some(&Value::Null) {
                record["next_run"] = Value::Null;
                changed = true;
            }
        }
        let scheduler = Arc::new(Self {
            dir,
            records: Mutex::new(records),
            notify: Notify::new(),
        });
        if changed {
            let records = scheduler.records.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(err) = scheduler.persist_locked(&records) {
                log::warn!("schedules startup rewrite failed: {}", err.message);
            }
        }
        scheduler
    }

    pub fn spawn_loop(self: &Arc<Self>, state: AppState) {
        let scheduler = self.clone();
        tokio::spawn(async move { scheduler.run_loop(state).await });
    }

    pub fn list(&self) -> Value {
        let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<Value> = records.clone();
        list.sort_by(|left, right| {
            let a = left.get("next_run").and_then(Value::as_i64);
            let b = right.get("next_run").and_then(Value::as_i64);
            match (a, b) {
                (Some(a), Some(b)) => a.cmp(&b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => left
                    .get("id")
                    .and_then(Value::as_str)
                    .cmp(&right.get("id").and_then(Value::as_str)),
            }
        });
        json!({ "schedules": list })
    }

    pub fn create(&self, body: &Value) -> Result<Value, ApiError> {
        let object = body
            .as_object()
            .ok_or_else(|| ApiError::bad_request("body must be an object"))?;
        let name = validate_name(object.get("name"))?;
        let cron = validate_cron(object.get("cron"))?;
        let script = validate_script(object.get("script"))?;
        let target = validate_target(object.get("target"))?;
        let kind = match object.get("type") {
            None | Some(Value::Null) => "lua".to_string(),
            Some(Value::String(kind)) if kind == "lua" => "lua".to_string(),
            Some(_) => return Err(ApiError::bad_request("invalid type (only lua)")),
        };
        let enabled = object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let now = unix_now();
        let next_run = if enabled {
            json!(compute_next(&cron, Local::now())?)
        } else {
            Value::Null
        };

        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let id = unique_id(&records);
        let record = json!({
            "id": id,
            "name": name,
            "type": kind,
            "cron": cron,
            "enabled": enabled,
            "target": { "shard": target },
            "script": script,
            "created_at": now,
            "updated_at": now,
            "next_run": next_run,
            "last_run": Value::Null,
        });
        records.push(record.clone());
        self.persist_locked(&records)?;
        drop(records);
        self.notify.notify_one();
        Ok(record)
    }

    pub fn update(&self, id: &str, body: &Value) -> Result<Value, ApiError> {
        let object = body
            .as_object()
            .ok_or_else(|| ApiError::bad_request("body must be an object"))?;
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let index = records
            .iter()
            .position(|record| record["id"].as_str() == Some(id))
            .ok_or_else(|| ApiError::not_found(format!("schedule not found: {id}")))?;
        let mut cron_changed = false;
        let mut enabled_changed = false;
        let mut record = records[index].clone();

        if object.contains_key("name") {
            record["name"] = json!(validate_name(object.get("name"))?);
        }
        if object.contains_key("cron") {
            let cron = validate_cron(object.get("cron"))?;
            record["cron"] = json!(cron);
            cron_changed = true;
        }
        if object.contains_key("script") {
            record["script"] = json!(validate_script(object.get("script"))?);
        }
        if object.contains_key("target") {
            record["target"] = json!({ "shard": validate_target(object.get("target"))? });
        }
        if object.contains_key("enabled") {
            record["enabled"] = json!(
                object
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| ApiError::bad_request("enabled must be bool"))?
            );
            enabled_changed = true;
        }
        if object.contains_key("type") {
            let kind = object.get("type").and_then(Value::as_str);
            if kind != Some("lua") {
                return Err(ApiError::bad_request("invalid type (only lua)"));
            }
        }
        if cron_changed || enabled_changed {
            let enabled = record
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            record["next_run"] = if enabled {
                let cron = record.get("cron").and_then(Value::as_str).unwrap_or("");
                json!(compute_next(cron, Local::now())?)
            } else {
                Value::Null
            };
        }
        record["updated_at"] = json!(unix_now());
        records[index] = record.clone();
        self.persist_locked(&records)?;
        drop(records);
        self.notify.notify_one();
        Ok(record)
    }

    pub fn delete(&self, id: &str) -> Result<Value, ApiError> {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let index = records
            .iter()
            .position(|record| record["id"].as_str() == Some(id))
            .ok_or_else(|| ApiError::not_found(format!("schedule not found: {id}")))?;
        records.remove(index);
        self.persist_locked(&records)?;
        drop(records);
        self.notify.notify_one();
        Ok(json!({ "ok": true }))
    }

    pub fn run_now(&self, state: &AppState, id: &str) -> Result<Value, ApiError> {
        let record = {
            let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
            records
                .iter()
                .find(|record| record["id"].as_str() == Some(id))
                .cloned()
                .ok_or_else(|| ApiError::not_found(format!("schedule not found: {id}")))?
        };
        let execution = execute_record(state, &record);
        self.record_execution(id, &execution, false, None);
        Ok(json!({
            "status": execution.status,
            "error": execution.error,
        }))
    }

    pub fn preview(cron: &str, count: usize) -> Result<Value, ApiError> {
        if !(1..=MAX_COUNT).contains(&count) {
            return Err(ApiError::bad_request("count must be 1..10"));
        }
        let parsed = parse_cron(cron)?;
        let mut cursor = Local::now();
        let mut next = Vec::with_capacity(count);
        for _ in 0..count {
            let occurrence = parsed
                .find_next_occurrence(&cursor, false)
                .map_err(|err| invalid_cron(err.to_string()))?;
            next.push(occurrence.timestamp());
            cursor = occurrence;
        }
        Ok(json!({ "next": next }))
    }

    async fn run_loop(self: Arc<Self>, state: AppState) {
        loop {
            let now = Local::now().timestamp();
            let due: Vec<String> = {
                let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
                records
                    .iter()
                    .filter(|record| {
                        record.get("enabled").and_then(Value::as_bool) == Some(true)
                            && record.get("type").and_then(Value::as_str) == Some("lua")
                            && record
                                .get("next_run")
                                .and_then(Value::as_i64)
                                .is_some_and(|next| next <= now)
                    })
                    .filter_map(|record| record.get("id").and_then(Value::as_str))
                    .map(ToString::to_string)
                    .collect()
            };
            if !due.is_empty() {
                for id in due {
                    let Some(record) = ({
                        let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
                        records
                            .iter()
                            .find(|record| record["id"].as_str() == Some(id.as_str()))
                            .cloned()
                    }) else {
                        continue;
                    };
                    let execution = execute_record(&state, &record);
                    let next = record
                        .get("cron")
                        .and_then(Value::as_str)
                        .and_then(|cron| compute_next(cron, Local::now()).ok());
                    self.record_execution(&id, &execution, true, next);
                }
                continue;
            }

            let next = {
                let records = self.records.lock().unwrap_or_else(|e| e.into_inner());
                records
                    .iter()
                    .filter(|record| {
                        record.get("enabled").and_then(Value::as_bool) == Some(true)
                            && record.get("type").and_then(Value::as_str) == Some("lua")
                    })
                    .filter_map(|record| record.get("next_run").and_then(Value::as_i64))
                    .min()
            };
            match next {
                Some(next) => {
                    let now = Local::now();
                    let target = Local.timestamp_opt(next, 0).single().unwrap_or(now);
                    let wait = (target - now)
                        .to_std()
                        .unwrap_or(Duration::ZERO)
                        .max(Duration::from_millis(5));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {},
                        _ = self.notify.notified() => {},
                    }
                }
                None => {
                    self.notify.notified().await;
                }
            }
        }
    }

    fn record_execution(
        &self,
        id: &str,
        execution: &Execution,
        update_next: bool,
        next_run: Option<i64>,
    ) {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = records
            .iter_mut()
            .find(|record| record["id"].as_str() == Some(id))
        else {
            return;
        };
        record["last_run"] = json!({
            "at": unix_now(),
            "status": execution.status,
            "error": execution.error,
            "output": "",
        });
        if update_next {
            record["next_run"] = next_run.map_or(Value::Null, |next| json!(next));
        }
        if let Err(err) = self.persist_locked(&records) {
            log::warn!("schedules save failed: {}", err.message);
        }
    }

    fn persist_locked(&self, records: &[Value]) -> Result<(), ApiError> {
        let mut conn = db::connect(&self.dir)?;
        let tx = conn.transaction().map_err(db::sqlite_err)?;
        tx.execute("DELETE FROM schedules", [])
            .map_err(db::sqlite_err)?;
        let now = db::now_ms();
        for record in records {
            let Some(id) = record.get("id").and_then(Value::as_str) else {
                continue;
            };
            tx.execute(
                "INSERT INTO schedules(id, record, updated_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, record.to_string(), now],
            )
            .map_err(db::sqlite_err)?;
        }
        tx.commit().map_err(db::sqlite_err)?;
        Ok(())
    }
}

fn execute_record(state: &AppState, record: &Value) -> Execution {
    let Some(script) = record.get("script").and_then(Value::as_str) else {
        return Execution {
            status: "error",
            error: Some("missing script".into()),
        };
    };
    let target = record
        .get("target")
        .and_then(|target| target.get("shard"))
        .and_then(Value::as_str)
        .unwrap_or("master");
    let Some(cluster_name) = state
        .current_cluster_name()
        .or_else(|| state.last_cluster_name())
    else {
        return Execution {
            status: "skipped",
            error: Some("no running instance".into()),
        };
    };
    let cluster = match state.resolve_cluster(Some(&cluster_name)) {
        Ok(cluster) => cluster,
        Err(err) => {
            return Execution {
                status: "skipped",
                error: Some(err.message),
            };
        }
    };
    let shard = if target == "master" {
        match cluster::select_shards(&cluster, Some("master")) {
            Ok(shards) => match shards.first() {
                Some(shard) => shard.name.clone(),
                None => {
                    return Execution {
                        status: "error",
                        error: Some("master shard not found".into()),
                    };
                }
            },
            Err(err) => {
                return Execution {
                    status: "error",
                    error: Some(err.message),
                };
            }
        }
    } else if cluster.shards.iter().any(|shard| shard.name == target) {
        target.to_string()
    } else {
        return Execution {
            status: "error",
            error: Some(format!("unknown shard: {target}")),
        };
    };
    let channel = ServerPaths::new(&state.dir)
        .lib
        .join(format!("console.{}.{}", cluster.name, shard));
    if !cmd::is_fifo(&channel) {
        return Execution {
            status: "skipped",
            error: Some("console channel not found".into()),
        };
    }
    let args = vec![
        "cmd".to_string(),
        "--json".to_string(),
        "--text-file".to_string(),
        "-".to_string(),
        "--dir".to_string(),
        state.dir.to_string_lossy().into_owned(),
        "--cluster".to_string(),
        cluster.root.to_string_lossy().into_owned(),
        "--shard".to_string(),
        shard.clone(),
    ];
    let line = one_line(script);
    let run = match cli::run(&args, Some(&line)) {
        Ok(run) => run,
        Err(err) => {
            return Execution {
                status: "error",
                error: Some(err.message),
            };
        }
    };
    let values = match run.json_lines() {
        Ok(values) => values,
        Err(err) => {
            return Execution {
                status: "error",
                error: Some(err.message),
            };
        }
    };
    match values.first() {
        Some(value) if value.get("ok").and_then(Value::as_bool) == Some(true) => Execution {
            status: "ok",
            error: None,
        },
        Some(value) => Execution {
            status: "error",
            error: Some(format!(
                "console send failed: {}",
                value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("dstjit cmd failed")
            )),
        },
        None if !run.success => Execution {
            status: "error",
            error: Some(format!(
                "dstjit cmd 退出码 {:?}: {}",
                run.code,
                run.stderr_tail()
            )),
        },
        None => Execution {
            status: "error",
            error: Some("dstjit cmd 没有输出".into()),
        },
    }
}

fn one_line(script: &str) -> String {
    script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.trim_end_matches(';').trim_end())
        .collect::<Vec<_>>()
        .join("; ")
}

fn validate_name(value: Option<&Value>) -> Result<String, ApiError> {
    let name = value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ApiError::bad_request("name is required"))?;
    if name.chars().count() > MAX_NAME {
        return Err(ApiError::bad_request("name is too long (max 100)"));
    }
    Ok(name.to_string())
}

fn validate_script(value: Option<&Value>) -> Result<String, ApiError> {
    let script = value
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad_request("script is required"))?;
    if script.len() > MAX_SCRIPT {
        return Err(ApiError::bad_request("script is too long (max 8 KB)"));
    }
    Ok(script.to_string())
}

fn validate_target(value: Option<&Value>) -> Result<String, ApiError> {
    let shard = value
        .and_then(|target| target.get("shard"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|shard| !shard.is_empty())
        .ok_or_else(|| ApiError::bad_request("target.shard is required"))?;
    if shard.len() > 100 {
        return Err(ApiError::bad_request("target.shard is too long"));
    }
    Ok(shard.to_string())
}

fn validate_cron(value: Option<&Value>) -> Result<String, ApiError> {
    let cron = value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|cron| !cron.is_empty())
        .ok_or_else(|| invalid_cron("empty cron"))?;
    parse_cron(cron)?;
    Ok(cron.to_string())
}

fn parse_cron(cron: &str) -> Result<Cron, ApiError> {
    let fields = cron.split_whitespace().count();
    if !(5..=6).contains(&fields) {
        return Err(invalid_cron(format!(
            "expected 5 or 6 fields, got {fields}"
        )));
    }
    Cron::from_str(cron).map_err(|err| invalid_cron(err.to_string()))
}

fn compute_next(cron: &str, from: DateTime<Local>) -> Result<i64, ApiError> {
    let parsed = parse_cron(cron)?;
    parsed
        .find_next_occurrence(&from, false)
        .map(|next| next.timestamp())
        .map_err(|err| invalid_cron(err.to_string()))
}

fn invalid_cron(detail: impl Into<String>) -> ApiError {
    ApiError::bad_request("invalid cron").with_detail("detail", json!(detail.into()))
}

fn unique_id(records: &[Value]) -> String {
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let mut counter = 0u64;
    loop {
        let suffix = seed.wrapping_add(counter) & 0xffff_ffff;
        let id = format!("sch_{suffix:08x}");
        if !records
            .iter()
            .any(|record| record["id"].as_str() == Some(&id))
        {
            return id;
        }
        counter = counter.wrapping_add(1);
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn read_records(dir: &std::path::Path) -> Vec<Value> {
    let Ok(conn) = db::connect(dir) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare("SELECT record FROM schedules ORDER BY rowid") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for row in rows {
        let Ok(text) = row else {
            continue;
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => records.push(value),
            _ => log::warn!("invalid schedule record in serve.sqlite3: {text}"),
        }
    }
    records
}
