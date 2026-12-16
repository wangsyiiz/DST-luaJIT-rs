//! `dstjit serve --lan` 集成用例：默认仍监听 127.0.0.1，`--lan` 改为 0.0.0.0 且端口不变。

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dstjit-lan-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("server")).unwrap();
        Self { root }
    }

    fn server(&self) -> PathBuf {
        self.root.join("server")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn spawn_serve(server: &Path, port: u16, extra: &[&str]) -> Child {
    Command::new(Path::new(env!("CARGO_BIN_EXE_dstjit")))
        .arg("serve")
        .arg("--dir")
        .arg(server)
        .arg("--bind")
        .arg(format!("127.0.0.1:{port}"))
        .args(extra)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dstjit serve")
}

fn wait_ready(port: u16, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("serve exited early: {status:?}");
        }
        let mut stream = match TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(300),
        ) {
            Ok(stream) => stream,
            Err(_) => {
                thread::sleep(Duration::from_millis(30));
                continue;
            }
        };
        let request = format!(
            "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let text = String::from_utf8_lossy(&response);
        if text.starts_with("HTTP/1.1 200") {
            return;
        }
        thread::sleep(Duration::from_millis(30));
    }
    panic!("serve did not become ready on 127.0.0.1:{port}");
}

fn listen_local_hex(port: u16) -> Option<String> {
    let text = fs::read_to_string("/proc/net/tcp").ok()?;
    let suffix = format!(":{port:04X}");
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4 || fields[3] != "0A" {
            continue;
        }
        if let Some(address) = fields[1].strip_suffix(&suffix) {
            return Some(address.to_string());
        }
    }
    None
}

fn http_get(port: u16, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect serve");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("bad HTTP response: {text}"));
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

#[test]
fn serve_no_git_disables_git_route() {
    let help = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(["serve", "--help"])
        .output()
        .expect("run serve --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--no-git"), "{help_text}");

    let fixture = Fixture::new("git");
    let refs_path = "/git/demo/info/refs?service=git-upload-pack";

    let default_port = free_port();
    let mut default_child = spawn_serve(&fixture.server(), default_port, &[]);
    wait_ready(default_port, &mut default_child);
    let (status, body) = http_get(default_port, refs_path);
    assert_eq!(status, 401, "default git route should require auth: {body}");
    let _ = default_child.kill();
    let _ = default_child.wait();

    let disabled_port = free_port();
    let mut disabled_child = spawn_serve(&fixture.server(), disabled_port, &["--no-git"]);
    wait_ready(disabled_port, &mut disabled_child);
    let (status, body) = http_get(disabled_port, refs_path);
    assert_eq!(status, 404, "--no-git should return 404: {body}");
    assert!(body.contains("Git 服务未启用"), "unexpected body: {body}");
    assert!(!body.contains("<html"), "must not fall back to SPA: {body}");
    let _ = disabled_child.kill();
    let _ = disabled_child.wait();
}

#[test]
fn serve_lan_binds_zero_address_and_keeps_port() {
    let help = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(["serve", "--help"])
        .output()
        .expect("run serve --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--lan"), "{help_text}");
    assert!(help_text.contains("--mcp"), "{help_text}");

    let fixture = Fixture::new("lan");

    let default_port = free_port();
    let mut default_child = spawn_serve(&fixture.server(), default_port, &[]);
    wait_ready(default_port, &mut default_child);
    let hex = listen_local_hex(default_port).expect("default listener entry in /proc/net/tcp");
    assert_eq!(hex, "0100007F", "expected 127.0.0.1, got {hex}");
    let _ = default_child.kill();
    let _ = default_child.wait();

    let lan_port = free_port();
    let mut lan_child = spawn_serve(&fixture.server(), lan_port, &["--lan", "--mcp"]);
    wait_ready(lan_port, &mut lan_child);
    let hex = listen_local_hex(lan_port).expect("lan listener entry in /proc/net/tcp");
    assert_eq!(hex, "00000000", "expected 0.0.0.0, got {hex}");

    let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"lan-mcp","version":"0.1"}}}"#;
    let mut stream = TcpStream::connect(("127.0.0.1", lan_port)).unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{lan_port}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{initialize}",
        initialize.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let response = String::from_utf8_lossy(&response);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("\"serverInfo\""), "{response}");
    assert!(
        response.to_ascii_lowercase().contains("mcp-session-id"),
        "{response}"
    );
    let _ = lan_child.kill();
    let output = lan_child.wait_with_output().expect("wait lan serve");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("0.0.0.0:{lan_port}")),
        "listening address not printed: {stdout}"
    );
}
