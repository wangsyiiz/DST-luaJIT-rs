//! `/api/doctor`：用假 dstjit 脚本验证 JSON 透传、非 0 退出、崩溃、超时与缓存。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const OK_JSON: &str = r#"{"ok":true,"checks":[{"name":"steamcmd","level":"ok","evidence":"/usr/bin/steamcmd"},{"name":"ports","level":"warn","evidence":"10999 in use"}],"summary":{"ok":1,"warn":1,"fail":0}}"#;
const FAIL_JSON: &str = r#"{"ok":false,"checks":[{"name":"steamcmd","level":"fail","evidence":"missing steamcmd"}],"summary":{"ok":0,"warn":0,"fail":1}}"#;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dstjit-doctor-api-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("server")).unwrap();
        fs::create_dir_all(root.join("saves")).unwrap();
        Self { root }
    }

    fn server(&self) -> PathBuf {
        self.root.join("server")
    }

    fn saves(&self) -> PathBuf {
        self.root.join("saves")
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn fake_bin(&self) -> PathBuf {
        let path = self.root.join("fake-dstjit");
        fs::write(
            &path,
            "#!/bin/sh\n\
             if [ -n \"$FAKE_DOCTOR_COUNTER\" ]; then echo run >> \"$FAKE_DOCTOR_COUNTER\"; fi\n\
             if [ -n \"$FAKE_DOCTOR_STDERR\" ]; then echo \"$FAKE_DOCTOR_STDERR\" >&2; fi\n\
             if [ -n \"$FAKE_DOCTOR_EXEC_SLEEP\" ]; then exec sleep \"$FAKE_DOCTOR_EXEC_SLEEP\"; fi\n\
             if [ -n \"$FAKE_DOCTOR_SLEEP\" ]; then sleep \"$FAKE_DOCTOR_SLEEP\"; fi\n\
             cat \"$FAKE_DOCTOR_JSON\"\n\
             exit \"${FAKE_DOCTOR_EXIT:-0}\"\n",
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Serve {
    child: Option<Child>,
    addr: SocketAddr,
}

/// 串行化「选空闲端口 → spawn serve → 绑定完成」，避免并行测试抢到同一端口。
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

impl Serve {
    fn spawn(fixture: &Fixture, extra_env: &[(&str, &str)]) -> Self {
        let _guard = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let mut command = Command::new(env!("CARGO_BIN_EXE_dstjit"));
        command
            .arg("serve")
            .arg("--dir")
            .arg(fixture.server())
            .arg("--saves-root")
            .arg(fixture.saves())
            .arg("--bind")
            .arg(addr.to_string())
            .env_remove("DSTJIT_BIN")
            .env("DSTJIT_BIN", fixture.fake_bin())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let child = command.spawn().expect("spawn dstjit serve");
        let mut serve = Self {
            child: Some(child),
            addr,
        };
        serve.wait_ready();
        serve
    }

    fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                panic!("serve exited early: {status:?}");
            }
            if let Ok((200, _)) = try_http(self.addr, "/api/health") {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
        panic!("serve did not become ready on {}", self.addr);
    }

    fn get(&self, path: &str) -> (u16, String) {
        http(self.addr, path)
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn try_http(addr: SocketAddr, path: &str) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(parse_response(&response))
}

fn http(addr: SocketAddr, path: &str) -> (u16, String) {
    try_http(addr, path).unwrap_or_else(|e| panic!("HTTP {path}: {e}"))
}

fn parse_response(bytes: &[u8]) -> (u16, String) {
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response header terminator");
    let header_text = String::from_utf8_lossy(&bytes[..split]).into_owned();
    let status = header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("status code");
    let body = &bytes[split + 4..];
    let chunked = header_text.lines().any(|line| {
        line.to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
    });
    let body = if chunked {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(end) = data.windows(2).position(|window| window == b"\r\n") {
        let size_text = String::from_utf8_lossy(&data[..end]);
        let size = usize::from_str_radix(size_text.trim().split(';').next().unwrap_or("0"), 16)
            .unwrap_or(0);
        data = &data[end + 2..];
        if size == 0 {
            break;
        }
        let take = size.min(data.len());
        out.extend_from_slice(&data[..take]);
        data = &data[(take + 2).min(data.len())..];
    }
    out
}

fn json_body(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("bad JSON: {e}: {text}"))
}

fn counter_runs(path: &Path) -> usize {
    fs::read_to_string(path)
        .map(|text| text.lines().filter(|line| !line.trim().is_empty()).count())
        .unwrap_or(0)
}

#[test]
fn doctor_returns_checks_for_ok_json() {
    let fixture = Fixture::new("ok");
    let json = fixture.write("ok.json", OK_JSON);
    let serve = Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_EXIT", "0"),
        ],
    );
    let (status, body) = serve.get("/api/doctor");
    assert_eq!(status, 200, "body={body}");
    let value = json_body(&body);
    assert_eq!(value["ok"], true);
    assert_eq!(value["raw_exit"], 0);
    assert_eq!(value["checks"].as_array().unwrap().len(), 2);
    assert_eq!(value["checks"][0]["name"], "steamcmd");
    assert_eq!(value["checks"][0]["level"], "ok");
    assert_eq!(value["checks"][0]["evidence"], "/usr/bin/steamcmd");
    assert_eq!(value["summary"]["warn"], 1);
}

#[test]
fn doctor_returns_checks_even_on_nonzero_exit() {
    let fixture = Fixture::new("fail");
    let json = fixture.write("fail.json", FAIL_JSON);
    let serve = Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_EXIT", "5"),
            ("FAKE_DOCTOR_STDERR", "doctor 存在 FAIL 项"),
        ],
    );
    let (status, body) = serve.get("/api/doctor");
    assert_eq!(status, 200, "body={body}");
    let value = json_body(&body);
    assert_eq!(value["ok"], false);
    assert_eq!(value["raw_exit"], 5);
    assert_eq!(value["checks"][0]["level"], "fail");
    assert!(
        value["stderr_tail"]
            .as_str()
            .unwrap_or_default()
            .contains("FAIL 项"),
        "body={body}"
    );
}

#[test]
fn doctor_crash_returns_500_with_stderr_tail() {
    let fixture = Fixture::new("crash");
    let json = fixture.write("crash.txt", "not json at all");
    let serve = Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_EXIT", "7"),
            ("FAKE_DOCTOR_STDERR", "kaput: loader exploded"),
        ],
    );
    let (status, body) = serve.get("/api/doctor");
    assert_eq!(status, 500, "body={body}");
    let value = json_body(&body);
    let error = value["error"].as_str().unwrap_or_default();
    assert!(error.contains("kaput: loader exploded"), "body={body}");
}

#[test]
fn doctor_timeout_returns_504() {
    let fixture = Fixture::new("timeout");
    let json = fixture.write("slow.json", OK_JSON);
    let serve = Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_EXEC_SLEEP", "5"),
            ("FAKE_DOCTOR_STDERR", "slow doctor"),
            ("DSTJIT_DOCTOR_TIMEOUT_MS", "200"),
        ],
    );
    let started = Instant::now();
    let (status, body) = serve.get("/api/doctor");
    assert_eq!(status, 504, "body={body}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "timeout took {:?}",
        started.elapsed()
    );
    let value = json_body(&body);
    assert!(
        value["error"].as_str().unwrap_or_default().contains("超时"),
        "body={body}"
    );
    assert!(
        value["error"]
            .as_str()
            .unwrap_or_default()
            .contains("slow doctor"),
        "body={body}"
    );
}

#[test]
fn doctor_cache_hits_and_refresh_bypasses() {
    let fixture = Fixture::new("cache");
    let json = fixture.write("ok.json", OK_JSON);
    let counter = fixture.root.join("counter");
    let counter_str = counter.to_str().unwrap().to_string();
    let serve = Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_SLEEP", "0.2"),
            ("FAKE_DOCTOR_COUNTER", &counter_str),
        ],
    );

    let first = Instant::now();
    assert_eq!(serve.get("/api/doctor").0, 200);
    let first_ms = first.elapsed();
    assert!(first_ms >= Duration::from_millis(150), "first={first_ms:?}");

    let second = Instant::now();
    assert_eq!(serve.get("/api/doctor").0, 200);
    let second_ms = second.elapsed();
    assert!(
        second_ms < Duration::from_millis(100),
        "second={second_ms:?}"
    );
    assert_eq!(counter_runs(&counter), 1);

    let refreshed = Instant::now();
    assert_eq!(serve.get("/api/doctor?refresh=1").0, 200);
    let refreshed_ms = refreshed.elapsed();
    assert!(
        refreshed_ms >= Duration::from_millis(150),
        "refresh={refreshed_ms:?}"
    );
    assert_eq!(counter_runs(&counter), 2);
}

#[test]
fn doctor_concurrent_requests_share_one_subprocess() {
    let fixture = Fixture::new("concurrent");
    let json = fixture.write("ok.json", OK_JSON);
    let counter = fixture.root.join("counter");
    let counter_str = counter.to_str().unwrap().to_string();
    let serve = Arc::new(Serve::spawn(
        &fixture,
        &[
            ("FAKE_DOCTOR_JSON", json.to_str().unwrap()),
            ("FAKE_DOCTOR_SLEEP", "0.3"),
            ("FAKE_DOCTOR_COUNTER", &counter_str),
        ],
    ));
    let barrier = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let serve = serve.clone();
        let barrier = barrier.clone();
        handles.push(thread::spawn(move || {
            barrier.wait();
            serve.get("/api/doctor").0
        }));
    }
    for handle in handles {
        assert_eq!(handle.join().unwrap(), 200);
    }
    assert_eq!(counter_runs(&counter), 1);
}
