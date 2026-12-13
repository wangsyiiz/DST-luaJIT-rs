//! 15b：shard 发现、run、cmd 的端到端用例。

use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
const CLUSTER: &str = "MyCluster";
const SHARDS: [(&str, bool); 3] = [("Master", true), ("Caves", false), ("CustomWorld", false)];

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
            "dstjit-cli15b-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn server(&self) -> PathBuf {
        self.path.join("server")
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

fn cluster_fixture(server: &Path) {
    let root = server.join("DoNotStarveTogether").join(CLUSTER);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("cluster.ini"), "[SHARD]\nshard_enabled = true\n").unwrap();
    for (name, master) in SHARDS {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("server.ini"),
            format!(
                "[SHARD]\nis_master = {}\n",
                if master { "true" } else { "false" }
            ),
        )
        .unwrap();
    }
}

fn fake_entry(server: &Path, script: &str) {
    let bin64 = server.join("bin64");
    fs::create_dir_all(&bin64).unwrap();
    let path = bin64.join(ENTRY);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn lib(server: &Path) -> PathBuf {
    server.join("bin64/lib64/dstjit")
}

fn shard_log(server: &Path, shard: &str) -> PathBuf {
    lib(server).join(format!("DSTJIT_{CLUSTER}_{shard}.log"))
}

fn console_channel(server: &Path, shard: &str) -> PathBuf {
    lib(server).join(format!("console.{CLUSTER}.{shard}"))
}

fn mkfifo(path: &Path) {
    let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) };
    assert_eq!(
        rc,
        0,
        "mkfifo {} failed: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(30));
    }
    predicate()
}

fn spawn_run(server: &Path, extra: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("run")
        .arg("--dir")
        .arg(server)
        .args(extra)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dstjit run")
}

fn stop_run(mut child: Child) -> std::process::ExitStatus {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("run did not exit after SIGTERM");
        }
        thread::sleep(Duration::from_millis(30));
    }
}

const PRINT_AND_EXIT: &str = "#!/bin/sh\necho \"READY VM:$DSTJIT_LUA_VM args=$*\"\nexit 0\n";

#[test]
fn run_all_sees_three_shards_and_passes_vm_env() {
    let temp = TempDir::new("run-all");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, PRINT_AND_EXIT);

    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--vm",
        "jit",
        "--no-console",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    for (name, _) in SHARDS {
        let text = read(&shard_log(&server, name));
        assert!(
            text.contains(&format!("-shard {name}")),
            "log {name}: {text}"
        );
        assert!(text.contains("-conf_dir"), "log {name}: {text}");
        assert!(text.contains("VM:jit"), "log {name}: {text}");
        assert!(
            stdout(&out).contains(&format!("[{CLUSTER}/{name}]")),
            "{}",
            stdout(&out)
        );
    }

    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--vm",
        "puc",
        "--no-console",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    for (name, _) in SHARDS {
        assert!(read(&shard_log(&server, name)).contains("VM:puc"));
    }
}

#[test]
fn run_master_and_exact_shard_selection() {
    let temp = TempDir::new("run-select");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, PRINT_AND_EXIT);

    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--shard",
        "master",
        "--no-console",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    assert!(read(&shard_log(&server, "Master")).contains("-shard Master"));
    assert!(!shard_log(&server, "Caves").exists());

    for (name, _) in SHARDS {
        let _ = fs::remove_file(shard_log(&server, name));
    }
    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--shard",
        "CustomWorld",
        "--no-console",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    assert!(read(&shard_log(&server, "CustomWorld")).contains("-shard CustomWorld"));
    assert!(!shard_log(&server, "Master").exists());
}

#[test]
fn run_unknown_shard_is_2_and_lists_candidates() {
    let temp = TempDir::new("run-nope");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, PRINT_AND_EXIT);
    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--shard",
        "nope",
    ]);
    assert_eq!(
        code(&out),
        2,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out) + &stderr(&out);
    for name in ["Master", "Caves", "CustomWorld"] {
        assert!(text.contains(name), "text={text}");
    }
}

#[test]
fn run_comma_selector_starts_exact_shards() {
    let temp = TempDir::new("run-comma");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, PRINT_AND_EXIT);

    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--shard",
        "Master,Caves",
        "--no-console",
    ]);
    assert_eq!(code(&out), 0, "stderr={}", stderr(&out));
    assert!(read(&shard_log(&server, "Master")).contains("-shard Master"));
    assert!(read(&shard_log(&server, "Caves")).contains("-shard Caves"));
    assert!(!shard_log(&server, "CustomWorld").exists());
}

#[test]
fn run_json_events_reports_started_exited_and_exit() {
    let temp = TempDir::new("run-json");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(
        &server,
        "#!/bin/sh\necho READY\nwhile :; do sleep 0.05; done\n",
    );
    let events = temp.path.join("events.jsonl");
    let file = fs::File::create(&events).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("run")
        .arg("--dir")
        .arg(&server)
        .arg("--skip-sign")
        .arg("--shard")
        .arg("master")
        .arg("--no-console")
        .arg("--json-events")
        .stdout(Stdio::from(file))
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dstjit run");

    assert!(
        wait_until(Duration::from_secs(5), || read(&events)
            .contains("\"event\":\"shard_started\"")),
        "no shard_started: {}",
        read(&events)
    );
    let status = stop_run(child);
    assert!(status.success(), "{status:?}");
    let text = read(&events);
    assert!(text.contains("\"event\":\"shard_started\""), "{text}");
    assert!(text.contains("\"event\":\"shard_exited\""), "{text}");
    assert!(text.contains("\"code\":0"), "{text}");
    assert!(text.contains("\"event\":\"run_exit\""), "{text}");
}

#[test]
fn run_forwards_sigterm_to_every_shard() {
    let temp = TempDir::new("run-term");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(
        &server,
        "#!/bin/sh\n\
         trap 'echo TERM >> \"${DSTJIT_LOG_PATH}.term\"; exit 0' TERM\n\
         echo READY\n\
         while :; do sleep 0.05; done\n",
    );
    let child = spawn_run(&server, &["--skip-sign", "--vm", "jit"]);

    for (name, _) in SHARDS {
        assert!(
            wait_until(Duration::from_secs(5), || read(&shard_log(&server, name))
                .contains("READY")),
            "no READY for {name}"
        );
    }
    let _ = stop_run(child);
    for (name, _) in SHARDS {
        let marker = PathBuf::from(format!("{}.term", shard_log(&server, name).display()));
        assert!(marker.is_file(), "no TERM marker for {name}");
    }
}

#[test]
fn run_returns_nonzero_when_a_shard_exits_nonzero() {
    let temp = TempDir::new("run-nonzero");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(
        &server,
        "#!/bin/sh\n\
         shard=''\n\
         prev=''\n\
         for arg in \"$@\"; do\n\
           if [ \"$prev\" = '-shard' ]; then shard=\"$arg\"; fi\n\
           prev=\"$arg\"\n\
         done\n\
         if [ \"$shard\" = 'CustomWorld' ]; then exit 7; fi\n\
         echo READY\n\
         while :; do sleep 0.05; done\n",
    );
    let out = dstjit(&[
        "run",
        "--dir",
        server.to_str().unwrap(),
        "--skip-sign",
        "--vm",
        "jit",
    ]);
    assert_ne!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        code(&out),
        7,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
}

const ECHO_STDIN: &str = "#!/bin/sh\n\
echo \"READY vm=$DSTJIT_LUA_VM args=$*\"\n\
while IFS= read -r line; do echo \"GOT:$line\"; done\n";

#[test]
fn cmd_sends_to_all_shards_and_waits() {
    let temp = TempDir::new("cmd-all");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, ECHO_STDIN);
    let child = spawn_run(&server, &["--skip-sign", "--vm", "puc"]);

    for (name, _) in SHARDS {
        let channel = lib(&server).join(format!("console.{CLUSTER}.{name}"));
        assert!(
            wait_until(Duration::from_secs(5), || {
                channel.exists() && read(&shard_log(&server, name)).contains("READY")
            }),
            "channel/log not ready for {name}"
        );
    }
    thread::sleep(Duration::from_millis(100));

    let out = dstjit(&[
        "cmd",
        "hello",
        "world",
        "--dir",
        server.to_str().unwrap(),
        "--shard",
        "all",
        "--wait",
        "--timeout",
        "2s",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    for (name, _) in SHARDS {
        assert!(text.contains(&format!("sent shard={name}")), "text={text}");
        assert!(text.contains("GOT:hello world"), "text={text}");
    }
    for (name, _) in SHARDS {
        assert!(
            read(&shard_log(&server, name)).contains("GOT:hello world"),
            "log {name} missing output"
        );
    }

    let _ = stop_run(child);
    for (name, _) in SHARDS {
        let channel = lib(&server).join(format!("console.{CLUSTER}.{name}"));
        assert!(!channel.exists(), "channel not cleaned: {name}");
    }

    let out = dstjit(&["cmd", "hi", "--dir", server.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        2,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        stdout(&out).contains("console channel not found"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn cmd_unknown_shard_is_2_and_lists_candidates() {
    let temp = TempDir::new("cmd-nope");
    let server = temp.server();
    cluster_fixture(&server);
    let out = dstjit(&[
        "cmd",
        "hi",
        "--dir",
        server.to_str().unwrap(),
        "--shard",
        "nope",
    ]);
    assert_eq!(
        code(&out),
        2,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out) + &stderr(&out);
    for name in ["Master", "Caves", "CustomWorld"] {
        assert!(text.contains(name), "text={text}");
    }
}

#[test]
fn cmd_defaults_to_master_not_all() {
    let temp = TempDir::new("cmd-default");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(&server, ECHO_STDIN);
    let child = spawn_run(&server, &["--skip-sign", "--vm", "jit"]);
    for (name, _) in SHARDS {
        let channel = lib(&server).join(format!("console.{CLUSTER}.{name}"));
        assert!(
            wait_until(Duration::from_secs(5), || {
                channel.exists() && read(&shard_log(&server, name)).contains("READY")
            }),
            "channel/log not ready for {name}"
        );
    }
    thread::sleep(Duration::from_millis(100));

    let out = dstjit(&[
        "cmd",
        "only",
        "master",
        "--dir",
        server.to_str().unwrap(),
        "--wait",
        "--timeout",
        "2s",
    ]);
    let _ = stop_run(child);
    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("sent shard=Master"), "text={text}");
    assert!(!text.contains("sent shard=Caves"), "text={text}");
    assert!(!text.contains("sent shard=CustomWorld"), "text={text}");
    assert!(read(&shard_log(&server, "Master")).contains("GOT:only master"));
    assert!(!read(&shard_log(&server, "Caves")).contains("GOT:only master"));
}

#[test]
fn cmd_strict_wait_timeout_is_4() {
    let temp = TempDir::new("cmd-strict");
    let server = temp.server();
    cluster_fixture(&server);
    fake_entry(
        &server,
        "#!/bin/sh\necho READY\nwhile IFS= read -r line; do :; done\n",
    );
    let child = spawn_run(&server, &["--skip-sign", "--shard", "master"]);
    let channel = lib(&server).join(format!("console.{CLUSTER}.Master"));
    assert!(wait_until(Duration::from_secs(5), || channel.exists()));
    // FIFO 文件先于 run 的 console 读线程创建，稍等读端就绪再发。
    thread::sleep(Duration::from_millis(100));
    let out = dstjit(&[
        "cmd",
        "silent",
        "--dir",
        server.to_str().unwrap(),
        "--shard",
        "master",
        "--wait",
        "--timeout",
        "200ms",
        "--strict",
    ]);
    let _ = stop_run(child);
    assert_eq!(
        code(&out),
        4,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
}

#[test]
fn cmd_json_text_file_stdin_sends_bytes_and_reports_lines() {
    let temp = TempDir::new("cmd-json-stdin");
    let server = temp.server();
    cluster_fixture(&server);
    let lib_dir = lib(&server);
    fs::create_dir_all(&lib_dir).unwrap();
    let channel = console_channel(&server, "Master");
    mkfifo(&channel);
    let log = shard_log(&server, "Master");
    fs::write(&log, "READY\n").unwrap();

    // O_RDWR 打开 FIFO 不会阻塞，也保证 cmd 的非阻塞写端能立刻打开。
    let mut reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&channel)
        .unwrap();
    let log_for_reader = log.clone();
    let reader = thread::spawn(move || {
        let mut buffer = vec![0u8; 4096];
        let count = reader.read(&mut buffer).unwrap();
        let received = buffer[..count].to_vec();
        let mut log_file = fs::OpenOptions::new()
            .append(true)
            .open(&log_for_reader)
            .unwrap();
        log_file.write_all(b"hello from lua\n").unwrap();
        received
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args([
            "cmd",
            "--json",
            "--text-file",
            "-",
            "--dir",
            server.to_str().unwrap(),
            "--wait",
            "--timeout",
            "2s",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dstjit cmd");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"print('hello')\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let received = reader.join().unwrap();

    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(received, b"print('hello')\n");
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).expect("cmd json");
    assert_eq!(value["ok"], true);
    assert_eq!(value["shard"], "Master");
    assert_eq!(value["returncode"], 0);
    assert_eq!(value["lines"], serde_json::json!(["hello from lua"]));
}

#[test]
fn cmd_json_missing_channel_keeps_exit_2() {
    let temp = TempDir::new("cmd-json-missing");
    let server = temp.server();
    cluster_fixture(&server);

    let out = dstjit(&[
        "cmd",
        "--json",
        "--dir",
        server.to_str().unwrap(),
        "--",
        "print('x')",
    ]);
    assert_eq!(
        code(&out),
        2,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).expect("cmd json");
    assert_eq!(value["ok"], false);
    assert_eq!(value["shard"], "Master");
    assert_eq!(value["error"], "console channel not found");
}

#[test]
fn cmd_json_marker_waits_past_unrelated_lines() {
    let temp = TempDir::new("cmd-json-marker");
    let server = temp.server();
    cluster_fixture(&server);
    let lib_dir = lib(&server);
    fs::create_dir_all(&lib_dir).unwrap();
    let channel = console_channel(&server, "Master");
    mkfifo(&channel);
    let log = shard_log(&server, "Master");
    fs::write(&log, "READY\n").unwrap();

    let mut reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&channel)
        .unwrap();
    let log_for_reader = log.clone();
    let reader = thread::spawn(move || {
        let mut buffer = vec![0u8; 4096];
        let count = reader.read(&mut buffer).unwrap();
        let mut log_file = fs::OpenOptions::new()
            .append(true)
            .open(&log_for_reader)
            .unwrap();
        log_file.write_all(b"noise line\n").unwrap();
        log_file
            .write_all(b"[00:00:01]: RemoteCommandInput: \"print(\\\"DSTJIT_X \\\")\"\n")
            .unwrap();
        log_file.flush().unwrap();
        thread::sleep(Duration::from_millis(300));
        log_file.write_all(b"DSTJIT_X result\n").unwrap();
        buffer[..count].to_vec()
    });

    let mut child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args([
            "cmd",
            "--json",
            "--text-file",
            "-",
            "--dir",
            server.to_str().unwrap(),
            "--wait",
            "--timeout",
            "2s",
            "--marker",
            "DSTJIT_X ",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dstjit cmd");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"print('marker')\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    reader.join().unwrap();

    assert_eq!(
        code(&out),
        0,
        "stdout={}\nstderr={}",
        stdout(&out),
        stderr(&out)
    );
    let value: serde_json::Value = serde_json::from_str(stdout(&out).trim()).expect("cmd json");
    assert_eq!(value["ok"], true);
    assert_eq!(value["lines"], serde_json::json!(["DSTJIT_X result"]));
}
