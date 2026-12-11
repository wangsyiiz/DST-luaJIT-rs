//! 1s 一次的后台采样：/proc/<pid>/stat utime+stime → CPU%，VmRSS → 内存 KB。
//!
//! CPU% 相对**单核**：`Δticks / HZ / Δt * 100`；多 shard 时对 tick 求和。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use crate::serve::state::{AppState, Sample, unix_now_secs};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

pub fn spawn_sampler(state: AppState) {
    thread::spawn(move || sampler_loop(&state));
}

fn sampler_loop(state: &AppState) {
    let mut previous: HashMap<u32, u64> = HashMap::new();
    let mut last = Instant::now();
    loop {
        thread::sleep(SAMPLE_INTERVAL);
        let pids = state.live_pids();
        if pids.is_empty() {
            previous.clear();
            last = Instant::now();
            continue;
        }

        let now = Instant::now();
        let elapsed = now.duration_since(last).as_secs_f64().max(0.001);
        last = now;

        let mut delta_ticks = 0u64;
        let mut rss_kb = 0u64;
        let mut seen = HashSet::new();
        let mut read_any = false;
        for (_, pid) in &pids {
            seen.insert(*pid);
            if let Some(ticks) = read_cpu_ticks(*pid) {
                read_any = true;
                if let Some(prev) = previous.get(pid)
                    && ticks > *prev
                {
                    delta_ticks += ticks - *prev;
                }
                previous.insert(*pid, ticks);
            }
            if let Some(kb) = read_rss_kb(*pid) {
                read_any = true;
                rss_kb += kb;
            }
        }
        previous.retain(|pid, _| seen.contains(pid));
        if !read_any {
            continue;
        }

        let hz = clock_ticks_per_second() as f64;
        let cpu_pct = delta_ticks as f64 / hz / elapsed * 100.0;
        state.push_sample(Sample {
            t: unix_now_secs(),
            cpu_pct: (cpu_pct * 100.0).round() / 100.0,
            rss_kb,
        });
    }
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
