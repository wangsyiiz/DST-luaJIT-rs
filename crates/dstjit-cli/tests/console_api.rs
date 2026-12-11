//! 17a：`dstjit serve` 后端 API 端到端用例（假可执行文件，不依赖真专服）。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
const CLUSTER: &str = "ConsoleCluster";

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
            "dstjit-console-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self { root };
        fixture.build_server();
        fixture
    }

    fn server(&self) -> PathBuf {
        self.root.join("server")
    }

    fn build_server(&self) {
        let server = self.server();
        let bin64 = server.join("bin64");
        fs::create_dir_all(&bin64).unwrap();
        let entry = bin64.join(ENTRY);
        fs::write(
            &entry,
            "#!/bin/sh\necho \"fake-start shard=$2\"\ni=0\nwhile :; do i=$((i+1)); done\n",
        )
        .unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();

        let cluster = server.join("DoNotStarveTogether").join(CLUSTER);
        fs::create_dir_all(cluster.join("Master")).unwrap();
        fs::write(
            cluster.join("cluster.ini"),
            "[SHARD]\nshard_enabled = true\n",
        )
        .unwrap();
        fs::write(
            cluster.join("Master/server.ini"),
            "[SHARD]\nis_master = true\n",
        )
        .unwrap();
        fs::write(
            cluster.join("Master/modoverrides.lua"),
            "return {\n  [\"12345\"] = { enabled = true, configuration_options = {} },\n}\n",
        )
        .unwrap();

        let mod_dir = server.join("mods/12345");
        fs::create_dir_all(&mod_dir).unwrap();
        fs::write(mod_dir.join("modinfo.lua"), "name = \"Test Mod\"\n").unwrap();
        fs::write(mod_dir.join("data.bin"), vec![0u8; 5000]).unwrap();
        fs::write(
            server.join("mods/dedicated_server_mods_setup.lua"),
            "ServerModSetup(\"12345\")\n",
        )
        .unwrap();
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
    fn spawn(server: &Path, extra: &[&str]) -> Self {
        let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let child = Command::new(env!("CARGO_BIN_EXE_dstjit"))
            .arg("serve")
            .arg("--dir")
            .arg(server)
            .arg("--bind")
            .arg(addr.to_string())
            .args(extra)
            .stdout(Stdio::piped())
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
            if let Ok((status, _)) = try_http(self.addr, "GET", "/api/health", None)
                && status == 200
            {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
        panic!("serve did not become ready on {}", self.addr);
    }

    fn http(&self, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
        http(self.addr, method, path, body)
    }

    fn stop_capture(mut self) -> String {
        let Some(mut child) = self.child.take() else {
            return String::new();
        };
        let _ = child.kill();
        let output = child.wait_with_output().expect("wait serve");
        String::from_utf8_lossy(&output.stderr).into_owned()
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
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn try_http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(parse_response(&response))
}

fn http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    try_http(addr, method, path, body).unwrap_or_else(|e| panic!("HTTP {method} {path}: {e}"))
}

fn parse_response(bytes: &[u8]) -> (u16, String) {
    let split = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response header terminator");
    let headers = String::from_utf8_lossy(&bytes[..split]).into_owned();
    let body = &bytes[split + 4..];
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("status code");
    let chunked = headers.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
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

fn wait_for_json(
    serve: &Serve,
    path: &str,
    timeout: Duration,
    mut predicate: impl FnMut(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + timeout;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let (status, body) = serve.http("GET", path, None);
        if status == 200 {
            last = json_body(&body);
            if predicate(&last) {
                return last;
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("condition not met for {path}; last={last}");
}

#[test]
fn console_backend_lifecycle_metrics_mods_plugins() {
    let fixture = Fixture::new("api");
    let server = fixture.server();
    let serve = Serve::spawn(&server, &["--history", "600"]);

    let (status, body) = serve.http("GET", "/api/health", None);
    assert_eq!(status, 200, "{body}");
    let health = json_body(&body);
    assert_eq!(health["ok"], true);
    assert!(health["version"].as_str().is_some_and(|v| !v.is_empty()));
    assert!(health["uptime_s"].as_u64().is_some());

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    let state = json_body(&body);
    assert_eq!(state["running"], false);
    assert_eq!(state["pids"], json!({}));
    assert_eq!(state["last_exit"], Value::Null);
    assert!(
        state["dir"]
            .as_str()
            .is_some_and(|dir| dir.ends_with("server"))
    );

    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["samples"], json!([]));

    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let started = json_body(&body);
    assert_eq!(started["running"], true);
    assert!(
        started["pids"]["Master"]
            .as_u64()
            .is_some_and(|pid| pid > 0)
    );

    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
    );
    assert_eq!(status, 409, "second start must conflict: {body}");

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    let state = json_body(&body);
    assert_eq!(state["running"], true);
    assert!(state["pids"]["Master"].as_u64().is_some());
    assert_eq!(state["vm"], "jit");
    assert_eq!(state["cluster"], CLUSTER);

    let metrics = wait_for_json(
        &serve,
        "/api/metrics?window=600",
        Duration::from_secs(10),
        |value| {
            let samples = value["samples"].as_array().cloned().unwrap_or_default();
            samples.len() >= 3
                && samples
                    .iter()
                    .any(|sample| sample["cpu_pct"].as_f64().is_some_and(|cpu| cpu > 0.0))
                && samples
                    .iter()
                    .all(|sample| sample["rss_kb"].as_u64().is_some_and(|kb| kb > 0))
        },
    );
    assert_eq!(metrics["interval_s"], 1);

    let (status, body) = serve.http("GET", "/api/logs?shard=Master&lines=50", None);
    assert_eq!(status, 200, "{body}");
    let lines = json_body(&body)["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        lines.iter().any(|line| line
            .as_str()
            .is_some_and(|text| text.contains("fake-start"))),
        "log lines: {lines:?}"
    );

    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["ok"], true);

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    let state = json_body(&body);
    assert_eq!(state["running"], false);
    assert_eq!(state["pids"], json!({}));
    assert!(state["last_exit"].is_object(), "last_exit: {state}");
    assert!(state["last_exit"]["code"].is_i64() || state["last_exit"]["signal"].is_i64());

    let (status, body) = serve.http("GET", "/api/mods", None);
    assert_eq!(status, 200, "{body}");
    let mods = json_body(&body)["mods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let test_mod = mods
        .iter()
        .find(|item| item["id"] == "12345")
        .expect("fixture mod listed");
    assert_eq!(test_mod["name"], "Test Mod");
    assert!(test_mod["size_kb"].as_u64().is_some_and(|kb| kb > 0));
    assert_eq!(test_mod["enabled"]["Master"], true);

    let (status, body) = serve.http(
        "POST",
        "/api/mods/add",
        Some(r#"{"id":"999","enable":true,"shard":"all"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["enabled"]["Master"], true);

    let (_, body) = serve.http("GET", "/api/mods", None);
    let mods = json_body(&body)["mods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        mods.iter()
            .any(|item| item["id"] == "999" && item["enabled"]["Master"] == true)
    );

    let (status, body) = serve.http(
        "DELETE",
        "/api/mods/999?purge_overrides=true&shard=all",
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["removed"], true);
    let overrides = fs::read_to_string(
        server
            .join("DoNotStarveTogether")
            .join(CLUSTER)
            .join("Master/modoverrides.lua"),
    )
    .unwrap();
    assert!(!overrides.contains("[\"999\"]"), "{overrides}");

    let (status, body) = serve.http("GET", "/api/plugins", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["plugins"], json!([]));
    let (status, _) = serve.http("GET", "/api/plugins/unknown", None);
    assert_eq!(status, 404);
}

#[test]
fn static_root_without_index_is_200_text() {
    let fixture = Fixture::new("static");
    let empty = fixture.root.join("empty-dist");
    fs::create_dir_all(&empty).unwrap();
    let serve = Serve::spawn(
        &fixture.server(),
        &["--static-dir", empty.to_str().unwrap()],
    );
    let (status, body) = serve.http("GET", "/", None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("前端未构建"), "{body}");
}

#[test]
fn static_root_serves_index_when_built() {
    let fixture = Fixture::new("index");
    let dist = fixture.root.join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(dist.join("index.html"), "<h1>console</h1>\n").unwrap();
    let serve = Serve::spawn(&fixture.server(), &["--static-dir", dist.to_str().unwrap()]);
    let (status, body) = serve.http("GET", "/", None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("console"), "{body}");
}

#[test]
fn non_loopback_bind_logs_warn() {
    let fixture = Fixture::new("bind");
    let port = free_port();
    let server = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("serve")
        .arg("--dir")
        .arg(fixture.server())
        .arg("--bind")
        .arg(format!("0.0.0.0:{port}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn serve");
    let mut serve = Serve {
        child: Some(server),
        addr: SocketAddr::from(([127, 0, 0, 1], port)),
    };
    serve.wait_ready();
    let stderr = serve.stop_capture();
    assert!(stderr.contains("WARN"), "stderr: {stderr}");
    assert!(stderr.contains("0.0.0.0"), "stderr: {stderr}");
}
