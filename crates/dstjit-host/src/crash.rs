//! 崩溃护栏：`dstjit.alive` 是 armed / skipped 两态哨兵。
//!
//! - 注入前读到 `armed` ⇒ 写 `skipped`，只跳这一次启动；下一轮照常注入；
//! - 注入成功后写 `armed`（pid、时间、exe sha256、build_id）；
//! - 进程正常退出时由 `atexit` 删除它。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static CLEANUP_PATH: OnceLock<PathBuf> = OnceLock::new();
static ATEXIT_REGISTERED: Once = Once::new();

/// 哨兵文件：`<sentinel_dir>/dstjit.alive`。
pub struct Sentinel {
    path: PathBuf,
}

/// 哨兵两态。文件不存在 = 没有上一次状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentinelState {
    /// 已装好钩子但还没正常退出。
    Armed,
    /// 上一轮因为 armed 跳过一次，本轮应正常注入。
    Skipped,
}

impl Sentinel {
    pub fn new(sentinel_dir: &Path) -> Self {
        Self {
            path: sentinel_dir.join("dstjit.alive"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取两态；文件不存在返回 `None`。旧格式（没有 `state=` 行）按 armed 处理。
    pub fn state(&self) -> Option<SentinelState> {
        if !self.path.exists() {
            return None;
        }
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Some(SentinelState::Armed);
        };
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("state=") {
                return Some(if value.trim().eq_ignore_ascii_case("skipped") {
                    SentinelState::Skipped
                } else {
                    SentinelState::Armed
                });
            }
        }
        Some(SentinelState::Armed)
    }

    /// 上一次是否 armed（注入成功但没正常退出）。
    pub fn previous_run_armed(&self) -> bool {
        self.state() == Some(SentinelState::Armed)
    }

    /// 读到 armed 后写 skipped：只跳这一次启动。
    pub fn write_skipped(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, "state=skipped\n")
    }

    /// 注入成功后写 armed，并注册正常退出时的删除动作。
    pub fn mark_alive(&self, exe_sha256: &str, build_id: &str) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&self.path)?;
        writeln!(file, "state=armed")?;
        writeln!(file, "pid={}", std::process::id())?;
        writeln!(file, "time={}", unix_seconds())?;
        writeln!(file, "exe_sha256={exe_sha256}")?;
        writeln!(file, "build_id={build_id}")?;

        let _ = CLEANUP_PATH.set(self.path.clone());
        ATEXIT_REGISTERED.call_once(|| unsafe {
            libc::atexit(cleanup);
        });
        Ok(())
    }

    /// 显式删除（正常退出或运维 reset 用）。
    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

extern "C" fn cleanup() {
    if let Some(path) = CLEANUP_PATH.get() {
        let _ = std::fs::remove_file(path);
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinel_two_states() {
        let dir = std::env::temp_dir().join(format!(
            "dstjit-sentinel-{}-{}",
            std::process::id(),
            unix_seconds()
        ));
        let sentinel = Sentinel::new(&dir);
        assert_eq!(sentinel.state(), None);

        sentinel
            .mark_alive("0123456789abcdef", "build-42")
            .expect("mark alive");
        assert_eq!(sentinel.state(), Some(SentinelState::Armed));
        let content = std::fs::read_to_string(sentinel.path()).expect("read sentinel");
        assert!(content.contains("state=armed"));
        assert!(content.contains(&format!("pid={}", std::process::id())));
        assert!(content.contains("exe_sha256=0123456789abcdef"));
        assert!(content.contains("build_id=build-42"));
        assert!(content.contains("time="));

        sentinel.write_skipped().expect("write skipped");
        assert_eq!(sentinel.state(), Some(SentinelState::Skipped));
        assert!(!sentinel.previous_run_armed());

        sentinel.clear();
        assert_eq!(sentinel.state(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
