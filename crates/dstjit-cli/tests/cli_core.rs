//! 15a：steam / install / uninstall / status / doctor 的端到端用例。

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-cli15a-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn dstjit(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(args)
        .output()
        .expect("run dstjit")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn sig_json(build: &str) -> String {
    format!(
        r#"{{
  "format_version": 2,
  "definition_revision": 1,
  "platform": "linux-x64",
  "role": "server",
  "build_id": {{"sha16": "{build}", "layout_digest": "00"}},
  "anchor": {{"name": "lua_newstate", "rva": "0x0", "pattern": "00"}},
  "backup_anchor": {{"name": "lua_pcall", "rva": "0x1", "pattern": "00"}},
  "anchor_distance": 1,
  "symbols": {{}}
}}"#
    )
}

fn fake_release(dir: &Path, build: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("libInjector.so"), b"shim-bytes").unwrap();
    fs::write(dir.join("libdstjit_host.so"), b"host-bytes").unwrap();
    fs::write(dir.join("libluajit-5.1.so.2"), b"luajit-bytes").unwrap();
    fs::write(dir.join("signatures_server.json"), sig_json(build)).unwrap();
}

fn fake_server(dir: &Path, original: &[u8]) {
    let bin64 = dir.join("bin64");
    fs::create_dir_all(&bin64).unwrap();
    fs::write(bin64.join(ENTRY), original).unwrap();
    fs::set_permissions(bin64.join(ENTRY), fs::Permissions::from_mode(0o755)).unwrap();
}

fn sha256(path: &Path) -> String {
    let out = Command::new("sha256sum").arg(path).output().unwrap();
    stdout(&out).split_whitespace().next().unwrap().to_string()
}

#[test]
fn steam_stub_success() {
    let temp = TempDir::new("steam-ok");
    let stub = temp.path.join("steamcmd");
    write_exec(&stub, "echo \"Success! App '343050' fully installed.\"");
    let server = temp.path.join("server");

    let out = dstjit(&[
        "steam",
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        stub.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let log_dir = server.join("bin64/lib64/dstjit");
    assert!(log_dir.join("dstjit-cli.log").is_file());
    let raw = fs::read_dir(&log_dir)
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("steamcmd-"))
        .expect("steamcmd raw log");
    assert!(
        fs::read_to_string(raw.path())
            .unwrap()
            .contains("fully installed")
    );
}

#[test]
fn steam_stub_failure_is_3() {
    let temp = TempDir::new("steam-fail");
    let stub = temp.path.join("steamcmd");
    write_exec(
        &stub,
        "echo \"ERROR! Failed to install app '343050'\" >&2\nexit 1",
    );
    let server = temp.path.join("server");

    let out = dstjit(&[
        "steam",
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        stub.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        3,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
}

#[test]
fn steam_exit0_without_success_line_is_3() {
    let temp = TempDir::new("steam-nomarker");
    let stub = temp.path.join("steamcmd");
    write_exec(&stub, "echo \"something else\"");
    let server = temp.path.join("server");

    let out = dstjit(&[
        "steam",
        "update",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        stub.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        3,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
}

#[test]
fn steam_missing_binary_is_3() {
    let temp = TempDir::new("steam-missing");
    let server = temp.path.join("server");
    let out = dstjit(&[
        "steam",
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        temp.path.join("nope").to_str().unwrap(),
    ]);
    assert_eq!(code(&out), 3, "stderr={}", stderr(&out));
}

#[test]
fn install_twice_uninstall_twice_is_idempotent() {
    let temp = TempDir::new("install");
    let server = temp.path.join("server");
    let release = temp.path.join("release");
    let original = b"ORIGINAL-SERVER-BINARY\x00\x01\x02";
    fake_server(&server, original);
    fake_release(&release, "0123456789abcdef");
    let before = sha256(&server.join("bin64").join(ENTRY));

    let args = [
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--from",
        release.to_str().unwrap(),
    ];
    let first = dstjit(&args);
    assert_eq!(
        code(&first),
        0,
        "stdout={}\nstderr={}",
        stdout(&first),
        stderr(&first)
    );

    let entry = server.join("bin64").join(ENTRY);
    let backup = server.join("bin64").join(format!("{ENTRY}_1"));
    assert!(
        fs::read_to_string(&entry)
            .unwrap()
            .contains("# dstjit-wrapper v1")
    );
    assert_eq!(fs::read(&backup).unwrap(), original);
    let lib = server.join("bin64/lib64/dstjit");
    for name in [
        "libInjector.so",
        "libdstjit_host.so",
        "libluajit-5.1.so.2",
        "signatures_server.json",
        "dstjit.json",
        "install.json",
    ] {
        assert!(lib.join(name).is_file(), "missing {name}");
    }
    let backup_before = sha256(&backup);

    let second = dstjit(&args);
    assert_eq!(code(&second), 0, "stderr={}", stderr(&second));
    assert!(
        fs::read_to_string(&entry)
            .unwrap()
            .contains("# dstjit-wrapper v1")
    );
    assert_eq!(sha256(&backup), backup_before, "backup rewritten");

    let removed = dstjit(&["uninstall", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&removed), 0, "stderr={}", stderr(&removed));
    assert_eq!(sha256(&entry), before, "original not restored");
    assert_eq!(fs::read(&entry).unwrap(), original);
    assert!(!backup.exists());
    assert!(!lib.exists());

    let removed_again = dstjit(&["uninstall", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&removed_again), 0, "stderr={}", stderr(&removed_again));
    assert!(stdout(&removed_again).contains("already clean"));
}

#[test]
fn install_missing_signature_is_4_and_leaves_entry() {
    let temp = TempDir::new("install-nosig");
    let server = temp.path.join("server");
    let release = temp.path.join("release");
    fake_server(&server, b"ORIGINAL");
    fs::create_dir_all(&release).unwrap();
    fs::write(release.join("libInjector.so"), b"shim").unwrap();
    fs::write(release.join("libdstjit_host.so"), b"host").unwrap();
    fs::write(release.join("libluajit-5.1.so.2"), b"luajit").unwrap();

    let out = dstjit(&[
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--from",
        release.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        4,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        fs::read(server.join("bin64").join(ENTRY)).unwrap(),
        b"ORIGINAL"
    );
}

#[test]
fn install_missing_artifacts_is_5() {
    let temp = TempDir::new("install-missing");
    let server = temp.path.join("server");
    let release = temp.path.join("release");
    fake_server(&server, b"ORIGINAL");
    fs::create_dir_all(&release).unwrap();
    fs::write(
        release.join("signatures_server.json"),
        sig_json("0123456789abcdef"),
    )
    .unwrap();

    let out = dstjit(&[
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--from",
        release.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
}

#[test]
fn status_reports_six_lines_and_judgement() {
    let temp = TempDir::new("status");
    let server = temp.path.join("server");
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let complete = [
        "1.0 INFO boot: shim loaded",
        "1.1 INFO hook: chdir installed at 0x1000",
        "1.2 INFO inject: triggered by ../data",
        "1.3 INFO config: lua_vm_type=jit disable_jit_when_server=false",
        "1.4 INFO verify: build_id=abc check=ok symbols=1",
        "1.5 INFO vm: mode=jit lib=libluajit.so symbols=1",
        "1.6 INFO World generated",
    ]
    .join("\n");
    fs::write(lib.join("DSTJIT_master.log"), format!("{complete}\n")).unwrap();

    let out = dstjit(&["status", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let text = stdout(&out);
    let status_lines: Vec<&str> = text
        .lines()
        .filter(|line| {
            ["boot", "hook", "inject", "config", "verify", "vm/world"]
                .iter()
                .any(|name| line.starts_with(name))
        })
        .collect();
    assert_eq!(status_lines.len(), 6, "text={text}");
    assert!(text.contains("boot     OK"), "text={text}");
    assert!(text.contains("vm/world OK"), "text={text}");
    assert!(text.contains("status: OK"), "text={text}");

    let failed = [
        "2.0 INFO boot: shim loaded",
        "2.1 ERROR hook: chdir install failed: no chdir",
        "2.2 INFO inject: triggered by ../data",
    ]
    .join("\n");
    fs::write(lib.join("DSTJIT_master.log"), format!("{failed}\n")).unwrap();
    let out = dstjit(&["status", "--dir", server.to_str().unwrap()]);
    assert_eq!(code(&out), 0);
    assert!(
        stdout(&out).contains("status: FAILED"),
        "text={}",
        stdout(&out)
    );
}

#[test]
fn status_json_is_machine_readable() {
    let temp = TempDir::new("status-json");
    let server = temp.path.join("server");
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(
        lib.join("dstjit-host.log"),
        "1 INFO boot: shim loaded\n\
         1 INFO hook: chdir installed\n\
         1 INFO inject: triggered by ../data\n\
         1 INFO config: lua_vm_type=jit\n\
         1 INFO verify: build_id=x check=ok\n\
         1 INFO vm: mode=jit\n\
         1 INFO World generated\n",
    )
    .unwrap();
    let out = dstjit(&["status", "--dir", server.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("\"status\": \"OK\""), "text={text}");
    assert!(text.contains("\"vm\": \"jit\""), "text={text}");
}

#[test]
fn status_json_reports_not_installed() {
    let temp = TempDir::new("status-install-none");
    let server = temp.path.join("server");
    fs::create_dir_all(&server).unwrap();

    let out = dstjit(&["status", "--dir", server.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let value: serde_json::Value = serde_json::from_str(stdout(&out).as_str()).unwrap();
    assert_eq!(value["installed"], false);
    assert_eq!(value["wrapper"], false);
    assert_eq!(value["libs"]["injector"], false);
    assert_eq!(value["libs"]["host"], false);
    assert_eq!(value["libs"]["luajit"], false);
}

#[test]
fn status_json_reports_fake_install() {
    let temp = TempDir::new("status-install-fake");
    let server = temp.path.join("server");
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("libInjector.so"), b"injector").unwrap();
    fs::write(
        server.join("bin64").join(ENTRY),
        "#!/bin/sh\n# dstjit-wrapper v1\n",
    )
    .unwrap();
    fs::write(lib.join("libdstjit_host.so"), b"host").unwrap();
    fs::write(lib.join("libluajit-5.1.so.2"), b"luajit").unwrap();

    let out = dstjit(&["status", "--dir", server.to_str().unwrap(), "--json"]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    let value: serde_json::Value = serde_json::from_str(stdout(&out).as_str()).unwrap();
    assert_eq!(value["installed"], true);
    assert_eq!(value["wrapper"], true);
    assert_eq!(value["libs"]["injector"], true);
    assert_eq!(value["libs"]["host"], true);
    assert_eq!(value["libs"]["luajit"], true);
}

#[test]
fn doctor_missing_steamcmd_fails_5() {
    let temp = TempDir::new("doctor-nosteam");
    let server = temp.path.join("server");
    fs::create_dir_all(&server).unwrap();
    let out = dstjit(&[
        "doctor",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        temp.path.join("missing").to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("steamcmd"), "text={text}");
    assert!(text.contains("FAIL"), "text={text}");
}

#[test]
fn doctor_signature_mismatch_fails_with_detail() {
    let temp = TempDir::new("doctor-sig");
    let server = temp.path.join("server");
    fake_server(&server, b"THIS-BINARY-HAS-A-DIFFERENT-HASH");
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(
        lib.join("signatures_server.json"),
        sig_json("0000000000000000"),
    )
    .unwrap();
    let stub = temp.path.join("steamcmd");
    write_exec(&stub, "exit 0");

    let out = dstjit(&[
        "doctor",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        stub.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    let sig_line = text
        .lines()
        .find(|line| line.starts_with("signature"))
        .expect("signature line");
    assert!(sig_line.contains("FAIL"), "line={sig_line}");
    assert!(sig_line.contains("db="), "line={sig_line}");
}

#[test]
fn doctor_json_ok_is_parseable_and_complete() {
    let temp = TempDir::new("doctor-json-ok");
    let server = temp.path.join("server");
    fs::create_dir_all(&server).unwrap();
    let stub = temp.path.join("steamcmd");
    write_exec(&stub, "exit 0");

    let out = dstjit(&[
        "doctor",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        stub.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(!text.contains("PASS"), "json output has human text: {text}");
    let value: serde_json::Value = serde_json::from_str(text.trim()).expect("doctor --json");
    assert_eq!(
        value.get("ok").and_then(serde_json::Value::as_bool),
        Some(true)
    );
    let checks = value
        .get("checks")
        .and_then(serde_json::Value::as_array)
        .expect("checks array");
    assert!(!checks.is_empty());
    for check in checks {
        for field in ["name", "level", "evidence"] {
            assert!(check.get(field).is_some(), "check missing {field}: {check}");
        }
        let level = check
            .get("level")
            .and_then(serde_json::Value::as_str)
            .unwrap();
        assert!(
            matches!(level, "ok" | "warn" | "fail"),
            "unexpected level {level}"
        );
    }
    let summary = value.get("summary").expect("summary");
    let ok = summary
        .get("ok")
        .and_then(serde_json::Value::as_u64)
        .unwrap();
    let warn = summary
        .get("warn")
        .and_then(serde_json::Value::as_u64)
        .unwrap();
    let fail = summary
        .get("fail")
        .and_then(serde_json::Value::as_u64)
        .unwrap();
    assert_eq!(ok + warn + fail, checks.len() as u64);
    assert_eq!(fail, 0);
}

#[test]
fn doctor_json_fail_exits_nonzero_without_human_text() {
    let temp = TempDir::new("doctor-json-fail");
    let server = temp.path.join("server");
    fs::create_dir_all(&server).unwrap();

    let out = dstjit(&[
        "doctor",
        "--dir",
        server.to_str().unwrap(),
        "--steamcmd",
        temp.path.join("missing").to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(
        code(&out),
        5,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(!text.contains("PASS"), "json output has human text: {text}");
    assert!(!text.contains("FAIL"), "json output has human text: {text}");
    assert_eq!(stderr(&out).trim(), "");
    let value: serde_json::Value = serde_json::from_str(text.trim()).expect("doctor --json");
    assert_eq!(
        value.get("ok").and_then(serde_json::Value::as_bool),
        Some(false)
    );
    let fail = value
        .get("summary")
        .and_then(|summary| summary.get("fail"))
        .and_then(serde_json::Value::as_u64)
        .unwrap();
    assert!(fail >= 1, "summary={}", value.get("summary").unwrap());
}

#[test]
fn help_uses_linux_wording() {
    for args in [
        vec!["sign", "--help"],
        vec!["verify", "--help"],
        vec!["check", "--help"],
        vec!["engine", "--help"],
        vec!["exports", "--help"],
        vec!["reset-sentinel", "--help"],
        vec!["plan", "--help"],
        vec!["steam", "install", "--help"],
        vec!["steam", "update", "--help"],
        vec!["mod", "add", "--help"],
        vec!["mod", "list", "--help"],
        vec!["mod", "remove", "--help"],
        vec!["mod", "search", "--help"],
        vec!["run", "--help"],
        vec!["cmd", "--help"],
        vec!["steam", "--help"],
        vec!["mod", "--help"],
        vec!["install", "--help"],
        vec!["uninstall", "--help"],
        vec!["status", "--help"],
        vec!["doctor", "--help"],
        vec!["update", "--help"],
    ] {
        let out = dstjit(&args);
        assert!(out.status.success(), "args={args:?}");
        let text = stdout(&out) + &stderr(&out);
        let lower = text.to_ascii_lowercase();
        assert!(!lower.contains("exe"), "args={args:?} text={text}");
        assert!(!lower.contains("winmm"), "args={args:?} text={text}");
        assert!(!text.contains("PE"), "args={args:?} text={text}");
        for line in text.lines() {
            let trimmed = line.trim_start();
            let mut chars = trimmed.chars();
            if chars.next() == Some('-')
                && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.next() == Some(',')
            {
                panic!("short option in help for {args:?}: {line}");
            }
        }
    }
}

#[test]
fn version_flags_include_version_and_commit() {
    let long = dstjit(&["--version"]);
    let upper = dstjit(&["-V"]);
    let lower = dstjit(&["-v"]);
    for out in [&long, &upper, &lower] {
        assert!(
            out.status.success(),
            "stdout={}\nstderr={}",
            stdout(out),
            stderr(out)
        );
    }
    assert_eq!(stdout(&long), stdout(&upper));
    assert_eq!(stdout(&long), stdout(&lower));
    let text = stdout(&long);
    assert!(text.starts_with("dstjit "), "text={text}");
    assert!(text.contains('(') && text.contains(')'), "text={text}");
    assert!(
        text.trim().len() > "dstjit 0.1.0 ()".len(),
        "missing commit: {text}"
    );
}
