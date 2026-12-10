//! 崩溃护栏：上次崩过就本次不注入 VM（只装壳，让服能起来）。
//!
//! 上游：`check_crash()` + `unsafedata` sentinel（`DontStarveInjector.cpp:353`）。
//! 专服无人值守 ⇒ 这条比客户端重要得多（`docs/03-injection.md` §8.5）。

use std::path::{Path, PathBuf};

/// 哨兵文件：进程正常运行时存在，正常退出时删除。
pub struct Sentinel {
    path: PathBuf,
}

impl Sentinel {
    pub fn new(state_dir: &Path) -> Self {
        Self { path: state_dir.join("dstjit.running") }
    }

    /// 上一次是否异常退出（文件还在 = 崩过）。
    pub fn previous_run_crashed(&self) -> bool {
        self.path.exists()
    }

    pub fn mark_running(&self) -> std::io::Result<()> {
        std::fs::write(&self.path, std::process::id().to_string())
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
