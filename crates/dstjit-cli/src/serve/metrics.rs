//! 1s 一次的后台采样：逐 shard 读 /proc/<pid>/stat 的 utime+stime → CPU%，
//! /proc/<pid>/status 的 VmRSS → 内存 KB。
//!
//! CPU% 相对**单核**：`Δticks / HZ / Δt * 100`；顶层值为各 shard 显示值之和。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use crate::serve::state::{AppState, Sample, ShardSample, unix_now_secs};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

pub fn spawn_sampler(state: AppState) {
    thread::spawn(move || sampler_loop(&state));
}

fn sampler_loop(state: &AppState) {
    let mut previous: HashMap<u32, u64> = HashMap::new();
    let mut last = Instant::now();
    // 第一次 start 之前不产样本；start 过之后，全停时持续产 0 样本。
    let mut armed = false;
    loop {
        thread::sleep(SAMPLE_INTERVAL);
        let mut pids = state.live_pids();
        pids.sort_by(|left, right| left.0.cmp(&right.0));
        if pids.is_empty() {
            previous.clear();
            last = Instant::now();
            if armed {
                state.push_sample(Sample {
                    t: unix_now_secs(),
                    cpu_pct: 0.0,
                    rss_kb: 0,
                    shards: Vec::new(),
                });
            }
            continue;
        }
        armed = true;

        let now = Instant::now();
        let elapsed = now.duration_since(last).as_secs_f64().max(0.001);
        last = now;

        let hz = clock_ticks_per_second() as f64;
        let mut shards = Vec::new();
        let mut seen = HashSet::new();
        for (name, pid) in &pids {
            seen.insert(*pid);
            let Some(ticks) = read_cpu_ticks(*pid) else {
                // 刚退出：下一条样本自然消失。
                previous.remove(pid);
                continue;
            };
            let Some(rss_kb) = read_rss_kb(*pid) else {
                // status 读不到：跳过本条，但保留 ticks 基线。
                previous.insert(*pid, ticks);
                continue;
            };
            let Some(prev) = previous.get(pid).copied() else {
                // 刚起：第一条只建立基线。
                previous.insert(*pid, ticks);
                continue;
            };
            let delta_ticks = ticks.saturating_sub(prev);
            previous.insert(*pid, ticks);
            let cpu_pct = delta_ticks as f64 / hz / elapsed * 100.0;
            shards.push(ShardSample {
                name: name.clone(),
                cpu_pct: round2(cpu_pct),
                rss_kb,
            });
        }
        previous.retain(|pid, _| seen.contains(pid));

        let cpu_pct = round2(shards.iter().map(|shard| shard.cpu_pct).sum());
        let rss_kb = shards.iter().map(|shard| shard.rss_kb).sum();
        state.push_sample(Sample {
            t: unix_now_secs(),
            cpu_pct,
            rss_kb,
            shards,
        });
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// /proc/<pid>/stat 的 utime+stime（clock ticks）。
fn read_cpu_ticks(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm 可能包含空格/括号，取最后一个 ')' 之后的字段。
    let end = text.rfind(')')?;
    let rest = text.get(end + 1..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // rest[0] = state(field 3)，utime 是 field 14 → 下标 11，stime field 15 → 下标 12。
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// /proc/<pid>/status 的 VmRSS（KB）。
fn read_rss_kb(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse().ok());
        }
    }
    None
}

fn clock_ticks_per_second() -> i64 {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz > 0 { hz } else { 100 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_cpu_and_rss_are_readable() {
        let pid = std::process::id();
        assert!(read_cpu_ticks(pid).is_some());
        assert!(read_rss_kb(pid).is_some_and(|kb| kb > 0));
        assert!(clock_ticks_per_second() > 0);
    }
}
