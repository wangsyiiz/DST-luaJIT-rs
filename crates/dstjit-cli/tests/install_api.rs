//! `/api/install`：真实 `dstjit status --json` 子进程 + 5s 缓存 + 失败透出 stderr。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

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
            "dstjit-install-api-{label}-{}-{stamp}",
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

    /// 造 `dstjit install` 的关键产物：wrapper 入口 + 三个 .so。
    fn fake_install(&self) {
        let lib = self.server().join("bin64/lib64/dstjit");
        fs::create_dir_all(&lib).unwrap();
        fs::write(
            self.server().join("bin64").join(ENTRY),
            "#!/bin/sh\n# dstjit-wrapper v1\n",
        )
        .unwrap();
        fs::write(lib.join("libInjector.so"), b"injector").unwrap();
        fs::write(lib.join("libdstjit_host.so"), b"host").unwrap();
        fs::write(lib.join("libluajit-5.1.so.2"), b"luajit").unwrap();
    }

    fn fake_bin(&self, body: &str) -> PathBuf {
        let path = self.root.join("fake-dstjit");
        fs::write(&path, body).unwrap();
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

impl Serve {
    fn spawn(fixture: &Fixture, dstjit_bin: &Path) -> Self {
        let _guard = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
            .arg("serve")
            .arg("--dir")
            .arg(fixture.server())
            .arg("--saves-root")
            .arg(fixture.saves())
            .arg("--bind")
            .arg(addr.to_string())
            .env("DSTJIT_BIN", dstjit_bin)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn dstjit serve");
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
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(parse_response(&response))
}

fn http(addr: SocketAddr, path: &str) -> (u16, String) {
    try_http(addr, path).expect("http")
}

fn parse_response(raw: &[u8]) -> (u16, String) {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    (status, body.to_string())
}

fn json_body(body: &str) -> Value {
    serde_json::from_str(body).expect("json body")
}

#[test]
fn install_endpoint_tracks_real_status_and_refresh() {
    let fixture = Fixture::new("real");
    let serve = Serve::spawn(&fixture, Path::new(env!("CARGO_BIN_EXE_dstjit")));

    let (status, body) = serve.get("/api/install");
    assert_eq!(status, 200, "body={body}");
    let value = json_body(&body);
    assert_eq!(value["ok"], true);
    assert_eq!(value["installed"], false);
    assert_eq!(value["libs"]["injector"], false);

    // 同一进程内手动“安装”后，`?refresh=1` 必须绕过 5s 缓存看到新状态。
    fixture.fake_install();
    let (status, body) = serve.get("/api/install?refresh=1");
    assert_eq!(status, 200, "body={body}");
    let value = json_body(&body);
    assert_eq!(value["ok"], true);
    assert_eq!(value["installed"], true);
    assert_eq!(value["wrapper"], true);
    assert_eq!(value["libs"]["injector"], true);
    assert_eq!(value["libs"]["host"], true);
    assert_eq!(value["libs"]["luajit"], true);
}

#[test]
fn install_endpoint_returns_500_with_stderr_tail() {
    let fixture = Fixture::new("fail");
    let fake = fixture.fake_bin("#!/bin/sh\necho 'status exploded' >&2\nexit 7\n");
    let serve = Serve::spawn(&fixture, &fake);

    let (status, body) = serve.get("/api/install");
    assert_eq!(status, 500, "body={body}");
    assert!(body.contains("status exploded"), "body={body}");
}

#[test]
fn install_endpoint_caches_for_five_seconds_and_refresh_bypasses() {
    let fixture = Fixture::new("cache");
    let counter = fixture.root.join("counter");
    let fake = fixture.fake_bin(&format!(
        "#!/bin/sh\necho run >> '{}'\nprintf '{{\"installed\":false}}'\n",
        counter.display()
    ));
    let serve = Serve::spawn(&fixture, &fake);

    let runs = || {
        fs::read_to_string(&counter)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    };

    assert_eq!(serve.get("/api/install").0, 200);
    assert_eq!(serve.get("/api/install").0, 200);
    assert_eq!(runs(), 1, "TTL 内的第二次请求应命中缓存");

    assert_eq!(serve.get("/api/install?refresh=1").0, 200);
    assert_eq!(runs(), 2, "refresh=1 必须绕过 5s 缓存");
}
