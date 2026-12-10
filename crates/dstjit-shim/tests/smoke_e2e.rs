//! 端到端冒烟用例（a–d + 分进程日志）。
//!
//! 运行前提：先 `cargo build`，`target/debug/` 下有
//! `smoke_exe`、`libdstjit_shim.so`、`libdstjit_host.so`。
//! 找不到产物时跳过（cargo test 在纯 clean 环境也可能只跑单元测试）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct Case {
    dir: PathBuf,
}

impl Case {
    fn new(name: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("dstjit-e2e-{name}-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).expect("create case dir");
        Self { dir }
    }

    fn config(&self, sentinel_dir: &Path, disable_jit_when_server: bool) -> PathBuf {
        let path = self.dir.join("dstjit.json");
        let json = format!(
            r#"{{"lua_vm_type":"jit","disable_jit_when_server":{disable_jit_when_server},"fail_safe":"run_game_and_log_error","log_level":"info","signatures":"sig.json","sentinel_dir":"{}"}}"#,
            sentinel_dir.display()
        );
        fs::write(&path, json).expect("write config");
        path
    }

    fn log(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

fn artifacts() -> Option<(PathBuf, PathBuf)> {
    let mut dir = std::env::current_exe().ok()?;
    for _ in 0..12 {
        dir = dir.parent()?.to_path_buf();
        let smoke = dir.join("smoke_exe");
        let shim = dir.join("libdstjit_shim.so");
        let host = dir.join("libdstjit_host.so");
        if smoke.exists() && shim.exists() && host.exists() {
            return Some((smoke, shim));
        }
    }
    None
}

fn run(
    case: &Case,
    smoke: &Path,
    shim: &Path,
    config: Option<&Path>,
    log_path: Option<&Path>,
    args: &[&str],
) -> Output {
    let mut cmd = Command::new(smoke);
    cmd.current_dir(&case.dir)
        .env("LD_PRELOAD", shim)
        .env("DSTJIT_SMOKE_DIR", case.dir.join("sandbox"))
        .env("DSTJIT_BUILD_ID", "e2e-build")
        .env_remove("DSTJIT_CONFIG")
        .env_remove("DSTJIT_LOG_PATH")
        .args(args.iter().copied());
    if let Some(config) = config {
        cmd.env("DSTJIT_CONFIG", config);
    }
    if let Some(log_path) = log_path {
        cmd.env("DSTJIT_LOG_PATH", log_path);
    }
    cmd.output().expect("run smoke_exe")
}

fn log_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn smoke_a_armed_skips_once_then_injects() {
    let Some((smoke, shim)) = artifacts() else {
        eprintln!("skip smoke_a: run `cargo build` first");
        return;
    };
    let case = Case::new("a");
    let sentinel_dir = case.dir.join("sentinel");
    fs::create_dir_all(&sentinel_dir).unwrap();
    let sentinel = sentinel_dir.join("dstjit.alive");
    fs::write(&sentinel, "state=armed\npid=preset\n").unwrap();
    let config = case.config(&sentinel_dir, true);
    let first_log = case.log("case-a1.log");
    let second_log = case.log("case-a2.log");

    let first = run(&case, &smoke, &shim, Some(&config), Some(&first_log), &[]);
    assert!(first.status.success(), "first exit={:?}", first.status);
    let text = log_text(&first_log);
    assert!(
        text.contains("crash: previous run did not exit cleanly, skipping inject"),
        "{text}"
    );
    assert!(
        !text.contains("hook: chdir installed"),
        "hook must not install:\n{text}"
    );
    assert!(
        sentinel.exists(),
        "armed sentinel must be rewritten, not deleted"
    );
    assert!(
        fs::read_to_string(&sentinel)
            .unwrap_or_default()
            .contains("state=skipped"),
        "sentinel should be skipped after the first run"
    );

    let second = run(&case, &smoke, &shim, Some(&config), Some(&second_log), &[]);
    assert!(second.status.success(), "second exit={:?}", second.status);
    let text = log_text(&second_log);
    assert!(
        text.contains("hook: chdir installed") && text.contains("inject: triggered by ../data"),
        "second run must inject normally:\n{text}"
    );
    assert!(!sentinel.exists(), "normal exit must remove the sentinel");
}

#[test]
fn smoke_b_normal_run_creates_then_removes_sentinel() {
    let Some((smoke, shim)) = artifacts() else {
        eprintln!("skip smoke_b: run `cargo build` first");
        return;
    };
    let case = Case::new("b");
    let sentinel_dir = case.dir.join("sentinel");
    let config = case.config(&sentinel_dir, true);
    let log = case.log("case-b.log");
    let sentinel = sentinel_dir.join("dstjit.alive");

    let out = run(&case, &smoke, &shim, Some(&config), Some(&log), &[]);
    assert!(out.status.success(), "exit={:?}", out.status);
    let text = log_text(&log);
    assert!(text.contains("inject: triggered by ../data"), "{text}");
    assert!(
        text.contains("sentinel: alive at"),
        "sentinel creation not logged:\n{text}"
    );
    assert!(
        !sentinel.exists(),
        "sentinel must be removed on normal exit"
    );
}

#[test]
fn smoke_c_bad_config_logs_and_defaults() {
    let Some((smoke, shim)) = artifacts() else {
        eprintln!("skip smoke_c: run `cargo build` first");
        return;
    };
    let case = Case::new("c");
    let bad = case.dir.join("bad.json");
    fs::write(&bad, "{ not json").unwrap();
    let log = case.log("case-c.log");

    let out = run(&case, &smoke, &shim, Some(&bad), Some(&log), &[]);
    assert!(out.status.success(), "exit={:?}", out.status);
    let text = log_text(&log);
    assert!(text.contains("ERROR config:"), "{text}");
    assert!(text.contains("config: lua_vm_type=jit"), "{text}");
    assert!(text.contains("disable_jit_when_server=true"), "{text}");
    assert!(!case.dir.join("unsafedata/dstjit.alive").exists());
}

#[test]
fn smoke_d_disable_jit_false_echoed() {
    let Some((smoke, shim)) = artifacts() else {
        eprintln!("skip smoke_d: run `cargo build` first");
        return;
    };
    let case = Case::new("d");
    let sentinel_dir = case.dir.join("sentinel");
    let config = case.config(&sentinel_dir, false);
    let log = case.log("case-d.log");

    let out = run(&case, &smoke, &shim, Some(&config), Some(&log), &[]);
    assert!(out.status.success(), "exit={:?}", out.status);
    let text = log_text(&log);
    assert!(
        text.contains("disable_jit_when_server=false"),
        "effective config not echoed:\n{text}"
    );
}

#[test]
fn smoke_role_master_and_caves_logs() {
    let Some((smoke, shim)) = artifacts() else {
        eprintln!("skip role: run `cargo build` first");
        return;
    };
    let case = Case::new("role");
    let sentinel_dir = case.dir.join("sentinel");
    let config = case.config(&sentinel_dir, true);

    let master = run(
        &case,
        &smoke,
        &shim,
        Some(&config),
        None,
        &["-shard", "master"],
    );
    assert!(master.status.success(), "master exit={:?}", master.status);
    let caves = run(
        &case,
        &smoke,
        &shim,
        Some(&config),
        None,
        &["-shard", "caves"],
    );
    assert!(caves.status.success(), "caves exit={:?}", caves.status);

    let master_log = case.dir.join("DSTJIT_master.log");
    let caves_log = case.dir.join("DSTJIT_caves.log");
    assert!(master_log.exists(), "missing {}", master_log.display());
    assert!(caves_log.exists(), "missing {}", caves_log.display());
    assert!(log_text(&master_log).contains("boot: shim loaded"));
    assert!(log_text(&caves_log).contains("boot: shim loaded"));
}
