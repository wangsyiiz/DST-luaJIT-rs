//! 1s 一次的后台采样：逐 shard、逐线程读 /proc，得到每核 CPU% 与总 RSS。
//!
//! CPU% 相对**单核**：`Δticks / HZ / Δt * 100`；shard/顶层为各核显示值之和。
//! 采样器生命周期完全跟随受控实例：start 成功即启动并清空上一轮，stop/自行
//! 退出即停止（保留本轮缓冲供图表冻结），与是否有浏览器请求无关。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use crate::serve::state::{AppState, CoreSample, Sample, ShardSample, unix_now_secs};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// 由受控实例启动触发；`generation` 用于让旧线程在 stop/重启后立刻退出，
/// 避免两轮运行同时写样本。
pub fn spawn_sampler(state: AppState, generation: u64) {
    thread::spawn(move || sampler_loop(&state, generation));
}

fn sampler_loop(state: &AppState, generation: u64) {
    let proc_root = proc_root();
    let mut previous: HashMap<(u32, u32), u64> = HashMap::new();
    let mut known_cores: HashMap<u32, HashSet<u32>> = HashMap::new();
    let mut last = Instant::now();
    loop {
        thread::sleep(SAMPLE_INTERVAL);
        if !state.metrics_generation_matches(generation) {
            break;
        }
        let mut pids = state.live_pids();
        // `live_pids` 会回收已退出的 run；实例若刚停，本轮不能补写样本。
        if !state.metrics_generation_matches(generation) {
            break;
        }
        pids.sort_by(|left, right| left.0.cmp(&right.0));
        if pids.is_empty() {
            previous.clear();
            known_cores.clear();
            last = Instant::now();
            continue;
        }

        let now = Instant::now();
        let elapsed = now.duration_since(last).as_secs_f64().max(0.001);
        last = now;
        let hz = clock_ticks_per_second() as f64;

        let mut shards = Vec::new();
        let mut seen_pids = HashSet::new();
        for (name, pid) in &pids {
            seen_pids.insert(*pid);
            let cores = sample_thread_cores(
                &proc_root,
                *pid,
                &mut previous,
                &mut known_cores,
                hz,
                elapsed,
            );
            let Some(rss_kb) = read_rss_kb(&proc_root, *pid) else {
                continue;
            };
            if cores.is_empty() {
                // 刚起：本条只建立线程基线。
                continue;
            }
            let cpu_pct = round2(cores.iter().map(|core| core.cpu_pct).sum());
            shards.push(ShardSample {
                name: name.clone(),
                cpu_pct,
                rss_kb,
                cores,
            });
        }
        previous.retain(|(pid, _), _| seen_pids.contains(pid));
        known_cores.retain(|pid, _| seen_pids.contains(pid));

        let cpu_pct = round2(shards.iter().map(|shard| shard.cpu_pct).sum());
        let rss_kb = shards.iter().map(|shard| shard.rss_kb).sum();
        state.push_sample(
            generation,
            Sample {
                t: unix_now_secs(),
                cpu_pct,
                rss_kb,
                shards,
            },
        );
    }
}

fn sample_thread_cores(
    proc_root: &Path,
    pid: u32,
    previous: &mut HashMap<(u32, u32), u64>,
    known_cores: &mut HashMap<u32, HashSet<u32>>,
    hz: f64,
    elapsed: f64,
) -> Vec<CoreSample> {
    let mut seen = HashSet::new();
    let mut by_core: HashMap<u32, u64> = HashMap::new();
    let mut observed = false;
    for tid in thread_ids(proc_root, pid) {
        seen.insert(tid);
        let Some((ticks, processor)) = read_thread_stat(proc_root, pid, tid) else {
            continue;
        };
        if let Some(prev) = previous.get(&(pid, tid)) {
            let delta = ticks.saturating_sub(*prev);
            *by_core.entry(processor).or_insert(0) += delta;
            observed = true;
        }
        previous.insert((pid, tid), ticks);
        known_cores.entry(pid).or_default().insert(processor);
    }
    previous.retain(|(other, tid), _| *other != pid || seen.contains(tid));
    if !observed {
        return Vec::new();
    }
    // 本间隔某个核零 tick 时 by_core 里可能完全没有它；把该 pid 见过的核
    // 全部补进结果，缺席的核以 0.0 输出，保证前端折线连续。
    if let Some(known) = known_cores.get(&pid) {
        for core in known {
            by_core.entry(*core).or_insert(0);
        }
    }
    let mut cores: Vec<CoreSample> = by_core
        .into_iter()
        .map(|(core, ticks)| CoreSample {
            core,
            cpu_pct: round2(ticks as f64 / hz / elapsed * 100.0),
        })
        .collect();
    cores.sort_by_key(|core| core.core);
    cores
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn thread_ids(proc_root: &Path, pid: u32) -> Vec<u32> {
    let Ok(entries) = fs::read_dir(proc_root.join(pid.to_string()).join("task")) else {
        return Vec::new();
    };
    let mut tids: Vec<u32> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    tids.sort();
    tids
}

/// /proc/<pid>/task/<tid>/stat 的 utime+stime 与 processor。
fn read_thread_stat(proc_root: &Path, pid: u32, tid: u32) -> Option<(u64, u32)> {
    let path = proc_root
        .join(pid.to_string())
        .join("task")
        .join(tid.to_string())
        .join("stat");
    let text = fs::read_to_string(path).ok()?;
    // comm 可能包含空格/括号，取最后一个 ')' 之后的字段。
    let end = text.rfind(')')?;
    let rest = text.get(end + 1..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // rest[0] = state(field 3)：utime(14)=11，stime(15)=12，processor(39)=36。
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    let processor: u32 = fields.get(36)?.parse().ok()?;
    Some((utime + stime, processor))
}

/// /proc/<pid>/status 的 VmRSS（KB）。
fn read_rss_kb(proc_root: &Path, pid: u32) -> Option<u64> {
    let text = fs::read_to_string(proc_root.join(pid.to_string()).join("status")).ok()?;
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

pub(crate) fn read_mem_total_kb(proc_root: &Path) -> u64 {
    let Ok(text) = fs::read_to_string(proc_root.join("meminfo")) else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
        }
    }
    0
}

pub(crate) fn read_cpu_count(proc_root: &Path) -> u64 {
    let Ok(text) = fs::read_to_string(proc_root.join("stat")) else {
        return 0;
    };
    text.lines()
        .filter(|line| {
            line.strip_prefix("cpu")
                .and_then(|rest| rest.chars().next())
                .is_some_and(|ch| ch.is_ascii_digit())
        })
        .count() as u64
}

pub(crate) fn proc_root() -> PathBuf {
    std::env::var_os("DSTJIT_PROC_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/proc"))
}

fn clock_ticks_per_second() -> i64 {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz > 0 { hz } else { 100 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp() -> Temp {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("dstjit-proc-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Temp(path)
    }

    fn stat_line(pid: u32, utime: u64, stime: u64, processor: u32) -> String {
        let mut fields = vec!["0".to_string(); 37];
        fields[0] = "S".into();
        fields[11] = utime.to_string();
        fields[12] = stime.to_string();
        fields[36] = processor.to_string();
        format!("{pid} (comm) {}", fields.join(" "))
    }

    fn write_task(root: &Path, pid: u32, tid: u32, ticks: u64, processor: u32) {
        let dir = root
            .join(pid.to_string())
            .join("task")
            .join(tid.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("stat"), stat_line(tid, ticks, 0, processor)).unwrap();
    }

    #[test]
    fn cores_are_grouped_and_sorted() {
        let temp = temp();
        let pid = 4242;
        write_task(&temp.0, pid, 11, 100, 1);
        write_task(&temp.0, pid, 12, 100, 0);
        fs::create_dir_all(temp.0.join(pid.to_string())).unwrap();
        fs::write(
            temp.0.join(pid.to_string()).join("status"),
            "VmRSS:\t  2048 kB\n",
        )
        .unwrap();
        fs::write(temp.0.join("meminfo"), "MemTotal:       16384000 kB\n").unwrap();
        fs::write(
            temp.0.join("stat"),
            "cpu  1 2 3 4 5 6 7 8 9 10\ncpu0 1 2 3\ncpu1 4 5 6\nintr 0\n",
        )
        .unwrap();

        let mut previous = HashMap::new();
        let mut known_cores = HashMap::new();
        assert!(
            sample_thread_cores(&temp.0, pid, &mut previous, &mut known_cores, 100.0, 1.0)
                .is_empty()
        );

        write_task(&temp.0, pid, 11, 150, 1);
        write_task(&temp.0, pid, 12, 130, 0);
        let cores = sample_thread_cores(
            &temp.0,
            pid,
            &mut previous,
            &mut known_cores,
            100.0,
            1.0,
        );
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[0].core, 0);
        assert!((cores[0].cpu_pct - 30.0).abs() < 0.01);
        assert_eq!(cores[1].core, 1);
        assert!((cores[1].cpu_pct - 50.0).abs() < 0.01);
        assert_eq!(read_rss_kb(&temp.0, pid), Some(2048));
        assert_eq!(read_mem_total_kb(&temp.0), 16_384_000);
        assert_eq!(read_cpu_count(&temp.0), 2);
    }

    #[test]
    fn idle_core_stays_in_cores_with_zero_pct() {
        let temp = temp();
        let pid = 4343;
        write_task(&temp.0, pid, 21, 100, 1);
        write_task(&temp.0, pid, 22, 100, 0);

        let mut previous = HashMap::new();
        let mut known_cores = HashMap::new();
        assert!(
            sample_thread_cores(&temp.0, pid, &mut previous, &mut known_cores, 100.0, 1.0)
                .is_empty()
        );

        // 核 1 本间隔有 50 tick，核 0 有 30 tick。
        write_task(&temp.0, pid, 21, 150, 1);
        write_task(&temp.0, pid, 22, 130, 0);
        let cores = sample_thread_cores(
            &temp.0,
            pid,
            &mut previous,
            &mut known_cores,
            100.0,
            1.0,
        );
        assert_eq!(cores.len(), 2);
        assert!((cores[1].cpu_pct - 50.0).abs() < 0.01);

        // 线程 21 迁到核 0 且本间隔零 tick：核 1 不在 by_core 里，
        // 但作为见过的核仍须以 0.0 输出。
        write_task(&temp.0, pid, 21, 150, 0);
        let cores = sample_thread_cores(
            &temp.0,
            pid,
            &mut previous,
            &mut known_cores,
            100.0,
            1.0,
        );
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[0].core, 0);
        assert!((cores[0].cpu_pct - 0.0).abs() < 0.01);
        assert_eq!(cores[1].core, 1);
        assert!((cores[1].cpu_pct - 0.0).abs() < 0.01);

        // 再过一帧，核 1 仍以 0.0 连续出现；核 0 恢复有 tick。
        write_task(&temp.0, pid, 21, 160, 0);
        let cores = sample_thread_cores(
            &temp.0,
            pid,
            &mut previous,
            &mut known_cores,
            100.0,
            1.0,
        );
        assert_eq!(cores.len(), 2);
        assert!((cores[0].cpu_pct - 10.0).abs() < 0.01);
        assert_eq!(cores[1].core, 1);
        assert!((cores[1].cpu_pct - 0.0).abs() < 0.01);
    }

    #[test]
    fn self_threads_and_rss_are_readable() {
        let root = proc_root();
        let pid = std::process::id();
        assert!(!thread_ids(&root, pid).is_empty());
        assert!(read_rss_kb(&root, pid).is_some_and(|kb| kb > 0));
        assert!(clock_ticks_per_second() > 0);
    }
}
