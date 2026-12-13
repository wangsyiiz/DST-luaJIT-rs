//! `DSTJIT_TICK` 日志解析、每 shard 环形缓冲与 `/api/tick` 形状。
//!
//! serve 起服后为每个 shard 起一个轻量 tail 线程，按偏移增量读 host 日志；
//! 每 600 tick 的 `DSTJIT_TICK` 行进入 series，正常退出时的
//! `DSTJIT_TICK_TOTAL` 单独保存。探针关闭时不建线程、不保留数据。

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::serve::state::{AppState, unix_now_secs};

const TAG: &str = "DSTJIT_TICK";
const TOTAL_TAG: &str = "DSTJIT_TICK_TOTAL";
const TAIL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq)]
pub struct TickSample {
    pub t: u64,
    pub n: u64,
    pub avg: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl TickSample {
    pub fn to_json(&self) -> Value {
        json!({
            "t": self.t,
            "n": self.n,
            "avg": self.avg,
            "p50": self.p50,
            "p95": self.p95,
            "p99": self.p99,
            "max": self.max,
        })
    }
}

struct ShardTick {
    series: VecDeque<TickSample>,
    total: Option<TickSample>,
}

pub struct TickStore {
    /// 配置有效值（`dstjit.json`/CLI 的 `tick_probe`）：决定下一次启动是否采样。
    probe: AtomicBool,
    /// 当前这次运行是否真的在采样（运行中且启动时探针开启）。
    active: AtomicBool,
    history: usize,
    shards: Mutex<HashMap<String, ShardTick>>,
}

pub struct TailHandle {
    pub stop: Arc<AtomicBool>,
    pub thread: JoinHandle<()>,
}

impl TickStore {
    pub fn new(probe: bool, history: usize) -> Self {
        Self {
            probe: AtomicBool::new(probe),
            active: AtomicBool::new(false),
            history: history.max(1),
            shards: Mutex::new(HashMap::new()),
        }
    }

    /// 配置有效值：下一次 start 是否注入探针。
    pub fn probe(&self) -> bool {
        self.probe.load(Ordering::SeqCst)
    }

    /// `PUT /api/config` 写入后立即更新内存有效值。
    pub fn set_probe(&self, enabled: bool) {
        self.probe.store(enabled, Ordering::SeqCst);
    }

    /// 当前这次运行是否真的在采样；`/api/tick.enabled` 与它一致。
    pub fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    /// 实例启动成功时置 true，stop/自行退出后置 false。
    pub fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
    }

    pub fn clear(&self) {
        self.shards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn register_shard(&self, shard: &str) {
        self.shards
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(shard.to_string())
            .or_default();
    }

    pub fn push_line(&self, fallback_shard: &str, line: &str) {
        let Some((is_total, shard, sample)) = parse_tick_line(line, fallback_shard) else {
            return;
        };
        let mut shards = self.shards.lock().unwrap_or_else(|e| e.into_inner());
        let ring = shards.entry(shard).or_default();
        if is_total {
            ring.total = Some(sample);
            return;
        }
        ring.series.push_back(sample);
        while ring.series.len() > self.history {
            ring.series.pop_front();
        }
    }

    /// `/api/tick` 的 JSON；`filter=None` 返回全部 shard。
    pub fn value(&self, filter: Option<&str>) -> Value {
        if !self.active() {
            return json!({ "enabled": false, "shards": [] });
        }
        let shards = self.shards.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries: Vec<(String, Value)> = shards
            .iter()
            .filter(|(name, _)| filter.is_none_or(|want| want == name.as_str()))
            .map(|(name, ring)| {
                let series: Vec<Value> = ring.series.iter().map(|s| s.to_json()).collect();
                let window = ring
                    .series
                    .back()
                    .map(|s| s.to_json())
                    .unwrap_or(Value::Null);
                let total = ring
                    .total
                    .as_ref()
                    .map(|s| s.to_json())
                    .unwrap_or(Value::Null);
                (
                    name.clone(),
                    json!({
                        "shard": name,
                        "window": window,
                        "series": series,
                        "total": total,
                    }),
                )
            })
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        json!({
            "enabled": true,
            "shards": entries.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
        })
    }
}

impl Default for ShardTick {
    fn default() -> Self {
        Self {
            series: VecDeque::new(),
            total: None,
        }
    }
}

/// 起一个 shard 的 tail 线程；探针关闭时返回 `None`。
pub fn spawn_tailer(
    state: AppState,
    shard: String,
    path: PathBuf,
    probe: bool,
) -> Option<TailHandle> {
    if !probe {
        return None;
    }
    state.tick.register_shard(&shard);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = thread::spawn(move || tail_loop(state, shard, path, flag));
    Some(TailHandle { stop, thread })
}

fn tail_loop(state: AppState, shard: String, path: PathBuf, stop: Arc<AtomicBool>) {
    let mut offset = 0u64;
    let mut pending = String::new();
    loop {
        drain_once(&state, &shard, &path, &mut offset, &mut pending);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(TAIL_INTERVAL);
    }
    // 退出前再读一次，尽量把 TOTAL 行收进来。
    drain_once(&state, &shard, &path, &mut offset, &mut pending);
}

fn drain_once(
    state: &AppState,
    shard: &str,
    path: &PathBuf,
    offset: &mut u64,
    pending: &mut String,
) {
    let len = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if len < *offset {
        *offset = 0;
        pending.clear();
    }
    if len <= *offset {
        return;
    }
    let Ok(mut file) = File::open(path) else {
        return;
    };
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return;
    }
    *offset += buf.len() as u64;
    pending.push_str(&String::from_utf8_lossy(&buf));
    while let Some(end) = pending.find('\n') {
        let line: String = pending.drain(..=end).collect();
        state
            .tick
            .push_line(shard, line.trim_end_matches(['\r', '\n']));
    }
}

/// 解析一行；返回 `(是否 TOTAL, shard, 样本)`。
pub fn parse_tick_line(line: &str, fallback_shard: &str) -> Option<(bool, String, TickSample)> {
    let (is_total, start) = if let Some(pos) = line.find(TOTAL_TAG) {
        (true, pos + TOTAL_TAG.len())
    } else if let Some(pos) = line.find(TAG) {
        (false, pos + TAG.len())
    } else {
        return None;
    };
    let rest = &line[start..];
    let mut shard = fallback_shard.to_string();
    let mut fields: HashMap<&str, f64> = HashMap::new();
    for token in rest.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        if key == "shard" {
            shard = value.to_string();
            continue;
        }
        if let Ok(parsed) = value.parse::<f64>() {
            fields.insert(key, parsed);
        }
    }
    let n = fields.get("n")?;
    let sample = TickSample {
        t: line_timestamp(line).unwrap_or_else(unix_now_secs),
        n: *n as u64,
        avg: *fields.get("avg")?,
        p50: *fields.get("p50")?,
        p95: *fields.get("p95")?,
        p99: *fields.get("p99")?,
        max: *fields.get("max")?,
    };
    Some((is_total, shard, sample))
}

fn line_timestamp(line: &str) -> Option<u64> {
    let first = line.split_whitespace().next()?;
    let value: f64 = first.parse().ok()?;
    (value.is_finite() && value >= 1.0e9).then_some(value as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_window_and_total_with_shard() {
        let line = "1797061633.087 INFO DSTJIT_TICK shard=Master n=600 avg=0.315 p50=0.231 p95=0.604 p99=1.068 max=303.410";
        let (total, shard, sample) = parse_tick_line(line, "fallback").unwrap();
        assert!(!total);
        assert_eq!(shard, "Master");
        assert_eq!(sample.t, 1797061633);
        assert_eq!(sample.n, 600);
        assert_eq!(sample.avg, 0.315);
        assert_eq!(sample.p50, 0.231);
        assert_eq!(sample.p95, 0.604);
        assert_eq!(sample.p99, 1.068);
        assert_eq!(sample.max, 303.410);

        let total_line = "1797062212.861 INFO DSTJIT_TICK_TOTAL shard=Caves n=17927 avg=0.315 p50=0.231 p95=0.604 p99=1.068 max=303.410";
        let (total, shard, sample) = parse_tick_line(total_line, "fallback").unwrap();
        assert!(total);
        assert_eq!(shard, "Caves");
        assert_eq!(sample.n, 17927);
    }

    #[test]
    fn missing_fields_are_ignored() {
        assert!(parse_tick_line("DSTJIT_TICK shard=Master n=600 avg=1.0", "Master").is_none());
        assert!(parse_tick_line("no tick line", "Master").is_none());
    }

    #[test]
    fn ring_keeps_newest_history_and_total() {
        let store = TickStore::new(true, 2);
        store.set_active(true);
        for n in 1..=3 {
            store.push_line(
                "Master",
                &format!("DSTJIT_TICK shard=Master n={n} avg=1.0 p50=1.0 p95=1.0 p99=1.0 max=1.0"),
            );
        }
        let value = store.value(Some("Master"));
        assert_eq!(value["enabled"], true);
        let series = value["shards"][0]["series"].as_array().unwrap();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0]["n"], 2);
        assert_eq!(series[1]["n"], 3);
        assert_eq!(value["shards"][0]["window"]["n"], 3);
        assert_eq!(value["shards"][0]["total"], Value::Null);
    }

    #[test]
    fn disabled_store_has_empty_shape() {
        let store = TickStore::new(false, 2);
        store.set_active(false);
        store.push_line(
            "Master",
            "DSTJIT_TICK shard=Master n=1 avg=1.0 p50=1.0 p95=1.0 p99=1.0 max=1.0",
        );
        assert_eq!(store.value(None), json!({ "enabled": false, "shards": [] }));
    }

    #[test]
    fn probe_alone_does_not_report_enabled() {
        // 配置开启但本次运行未启动：tick_active=false，`/api/tick.enabled` 也为 false。
        let store = TickStore::new(true, 2);
        assert!(store.probe());
        assert!(!store.active());
        assert_eq!(store.value(None), json!({ "enabled": false, "shards": [] }));
    }
}
