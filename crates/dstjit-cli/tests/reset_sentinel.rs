//! `dstjit reset-sentinel` 的最小端到端测试。

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn reset_sentinel_removes_alive_file() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("dstjit-reset-{}-{stamp}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let sentinel = dir.join("dstjit.alive");
    fs::write(&sentinel, "preset").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("reset-sentinel")
        .arg("--dir")
        .arg(PathBuf::from(&dir))
        .output()
        .expect("run dstjit");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !sentinel.exists(),
        "reset-sentinel did not remove {}",
        sentinel.display()
    );

    let _ = fs::remove_dir_all(&dir);
}
