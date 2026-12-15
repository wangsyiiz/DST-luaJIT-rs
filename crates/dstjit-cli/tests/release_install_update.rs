//! 本地 mock GitHub release：install 缓存/下载/校验 + update 自更新/--jit。

use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
const API_LATEST: &str = "/repos/wangsyiiz/DST-luaJIT-rs/releases/latest";

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-release-test-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug)]
struct RecordedRequest {
    path: String,
    authorization: Option<String>,
}

struct MockState {
    routes: Mutex<HashMap<String, (u16, Vec<u8>)>>,
    requests: Mutex<Vec<RecordedRequest>>,
    stop: AtomicBool,
}

struct MockServer {
    base: String,
    state: Arc<MockState>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(MockState {
            routes: Mutex::new(HashMap::new()),
            requests: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let thread_state = Arc::clone(&state);
        let handle = thread::spawn(move || {
            while !thread_state.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => serve_connection(stream, &thread_state),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base: format!("http://{addr}"),
            state,
            handle: Some(handle),
        }
    }

    fn route(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.state
            .routes
            .lock()
            .unwrap()
            .insert(path.to_string(), (status, body.into()));
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.state.requests.lock().unwrap().clone()
    }

    fn request_count(&self) -> usize {
        self.state.requests.lock().unwrap().len()
    }

    fn asset_requests(&self) -> Vec<RecordedRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.path.starts_with("/assets/"))
            .collect()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn serve_connection(mut stream: TcpStream, state: &MockState) {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                raw.extend_from_slice(&buf[..count]);
                if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
                if raw.len() > 64 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let path = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();
    let mut authorization = None;
    for line in text.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("authorization")
        {
            authorization = Some(value.trim().to_string());
        }
    }
    state.requests.lock().unwrap().push(RecordedRequest {
        path: path.clone(),
        authorization,
    });
    let response = state.routes.lock().unwrap().get(&path).cloned();
    let (status, body) = response.unwrap_or_else(|| {
        (
            404,
            b"{\"message\":\"Not Found\"}".to_vec(),
        )
    });
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn sig_json(build: &str) -> Vec<u8> {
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
    .into_bytes()
}

fn make_zip(entries: &[(&str, Vec<u8>, u32)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes, mode) in entries {
        let options = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn jit_zip(version: &str, marker: &str) -> Vec<u8> {
    make_zip(&[
        ("libInjector.so", format!("shim-{marker}").into_bytes(), 0o755),
        ("libdstjit_host.so", format!("host-{marker}").into_bytes(), 0o755),
        (
            "libluajit-p1a-p4-p6a.so",
            format!("luajit-{marker}").into_bytes(),
            0o755,
        ),
        (
            "liblua51ref-gcc9.so",
            format!("lua51ref-{marker}").into_bytes(),
            0o755,
        ),
        ("signatures_server.json", sig_json("0123456789abcdef"), 0o644),
        (
            "VERSION",
            format!("version={version}\ncommit=deadbeef\n").into_bytes(),
            0o644,
        ),
    ])
}

fn release_json(base: &str, tag: &str, names: &[&str]) -> Vec<u8> {
    let assets: Vec<Value> = names
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "browser_download_url": format!("{base}/assets/{name}"),
            })
        })
        .collect();
    serde_json::to_vec(&json!({ "tag_name": tag, "assets": assets })).unwrap()
}

/// 注册 release 与资源（自动生成 SHA256SUMS）。
fn publish_release(
    mock: &MockServer,
    tag: &str,
    files: &[(&str, Vec<u8>)],
    latest: bool,
) -> Vec<RecordedRequest> {
    let mut sums = String::new();
    let mut names: Vec<&str> = Vec::new();
    for (name, bytes) in files {
        mock.route(&format!("/assets/{name}"), 200, bytes.clone());
        sums.push_str(&format!("{}  {name}\n", sha256_hex(bytes)));
        names.push(name);
    }
    mock.route("/assets/SHA256SUMS", 200, sums.into_bytes());
    names.push("SHA256SUMS");
    mock.route(
        &format!("/repos/wangsyiiz/DST-luaJIT-rs/releases/tags/{tag}"),
        200,
        release_json(&mock.base, tag, &names),
    );
    if latest {
        mock.route(API_LATEST, 200, release_json(&mock.base, tag, &names));
    }
    Vec::new()
}

fn dstjit_command(bin: &Path, mock: &MockServer, home: &Path) -> Command {
    let mut command = Command::new(bin);
    command
        .env("DSTJIT_GITHUB_API_BASE", &mock.base)
        .env("DSTJIT_HOME", home)
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .env_remove("DSTJIT_GITHUB_TOKEN")
        .env_remove("DSTJIT_DIR")
        .env_remove("DSTJIT_REF_SO");
    command
}

fn output_text(out: &Output) -> String {
    format!(
        "status={:?}\nstdout={}\nstderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn stdout_json(out: &Output) -> Value {
    assert!(
        out.status.success(),
        "command failed: {}",
        output_text(out)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).unwrap_or_else(|error| {
        panic!("invalid JSON ({error}): {}", output_text(out));
    })
}

fn make_server(root: &Path) -> PathBuf {
    let server = root.join("server");
    let bin64 = server.join("bin64");
    fs::create_dir_all(&bin64).unwrap();
    let entry = bin64.join(ENTRY);
    fs::write(&entry, b"ORIGINAL-SERVER-BINARY\x00\x01\x02").unwrap();
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
    server
}

fn current_version(bin: &Path) -> String {
    let out = Command::new(bin).arg("--version").output().unwrap();
    assert!(out.status.success(), "{}", output_text(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .nth(1)
        .unwrap_or("0.1.0")
        .to_string()
}

fn different_version(current: &str) -> String {
    if current == "9.9.9" {
        "8.8.8".to_string()
    } else {
        "9.9.9".to_string()
    }
}

#[test]
fn install_cache_download_refresh_and_from() {
    let temp = TempDir::new("install-cache");
    let mock = MockServer::new();
    let home = temp.0.join("dstjit-home");
    let server = make_server(&temp.0);
    let version = current_version(Path::new(env!("CARGO_BIN_EXE_dstjit")));
    let zip = jit_zip(&version, "v1");
    publish_release(
        &mock,
        &format!("v{version}"),
        &[("dstjit-jit-linux-x64.zip", zip.clone())],
        true,
    );

    let first = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["install", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(first.status.success(), "{}", output_text(&first));
    let first_text = String::from_utf8_lossy(&first.stdout);
    assert!(first_text.contains("source=downloaded"), "{first_text}");
    assert!(first_text.contains("zip="), "{first_text}");
    assert!(first_text.contains("artifact=shim"), "{first_text}");
    assert!(first_text.contains("artifact=lua51ref"), "{first_text}");

    let cache_zip = home.join("dstjit-jit-linux-x64.zip");
    assert_eq!(fs::read(&cache_zip).unwrap(), zip);
    let home_mode = fs::metadata(&home).unwrap().permissions().mode() & 0o777;
    assert_eq!(home_mode, 0o700, "home permissions");
    assert_eq!(
        fs::read(home.join("liblua51ref-gcc9.so")).unwrap(),
        b"lua51ref-v1"
    );

    let lib = server.join("bin64/lib64/dstjit");
    for name in [
        "libInjector.so",
        "libdstjit_host.so",
        "libluajit-p1a-p4-p6a.so",
        "liblua51ref-gcc9.so",
        "signatures_server.json",
        "install.json",
    ] {
        assert!(lib.join(name).is_file(), "missing {name}");
    }
    assert_eq!(fs::read(lib.join("libInjector.so")).unwrap(), b"shim-v1");
    assert_eq!(
        fs::read(lib.join("liblua51ref-gcc9.so")).unwrap(),
        b"lua51ref-v1"
    );
    let first_requests = mock.requests();
    assert!(
        first_requests
            .iter()
            .any(|request| request.path == API_LATEST),
        "requests={first_requests:?}"
    );
    assert!(
        first_requests
            .iter()
            .all(|request| request.authorization.is_none()),
        "anonymous request sent Authorization: {first_requests:?}"
    );

    // 清掉目标后第二次 install：只用本地缓存，不再发任何网络请求。
    let uninstall = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["uninstall", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(uninstall.status.success(), "{}", output_text(&uninstall));
    let before = mock.request_count();
    let second = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["install", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(second.status.success(), "{}", output_text(&second));
    assert!(
        String::from_utf8_lossy(&second.stdout).contains("source=cache"),
        "{}",
        output_text(&second)
    );
    assert_eq!(mock.request_count(), before, "cache install hit network");
    assert_eq!(
        fs::read(server.join("bin64/lib64/dstjit/libInjector.so")).unwrap(),
        b"shim-v1"
    );

    // --refresh 强制重新下载。
    let _ = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["uninstall", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    let before_refresh = mock.request_count();
    let refreshed = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["install", "--dir", server.to_str().unwrap(), "--refresh"])
    .output()
    .unwrap();
    assert!(refreshed.status.success(), "{}", output_text(&refreshed));
    assert!(
        String::from_utf8_lossy(&refreshed.stdout).contains("source=downloaded"),
        "{}",
        output_text(&refreshed)
    );
    assert!(
        mock.request_count() > before_refresh,
        "refresh did not redownload"
    );

    // --from 旧路径仍可用，且不发网络请求。
    let local_release = temp.0.join("local-release");
    fs::create_dir_all(&local_release).unwrap();
    fs::write(local_release.join("libInjector.so"), b"shim-local").unwrap();
    fs::write(local_release.join("libdstjit_host.so"), b"host-local").unwrap();
    fs::write(local_release.join("libluajit-5.1.so.2"), b"luajit-local").unwrap();
    fs::write(
        local_release.join("signatures_server.json"),
        sig_json("0123456789abcdef"),
    )
    .unwrap();
    let _ = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args(["uninstall", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    let before_local = mock.request_count();
    let local = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args([
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--from",
        local_release.to_str().unwrap(),
    ])
    .output()
    .unwrap();
    assert!(local.status.success(), "{}", output_text(&local));
    assert!(
        String::from_utf8_lossy(&local.stdout).contains("source=local"),
        "{}",
        output_text(&local)
    );
    assert_eq!(mock.request_count(), before_local, "--from hit network");
    assert_eq!(
        fs::read(server.join("bin64/lib64/dstjit/libInjector.so")).unwrap(),
        b"shim-local"
    );
}

#[test]
fn install_tag_uses_tag_cache_and_bad_sha_does_not_cache() {
    let temp = TempDir::new("install-tag");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    let server = make_server(&temp.0);
    let version = current_version(Path::new(env!("CARGO_BIN_EXE_dstjit")));
    let tag = format!("v{version}");
    let zip = jit_zip(&version, "tag");
    publish_release(
        &mock,
        &tag,
        &[("dstjit-jit-linux-x64.zip", zip.clone())],
        false,
    );
    let out = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args([
        "install",
        "--dir",
        server.to_str().unwrap(),
        "--tag",
        &tag,
    ])
    .output()
    .unwrap();
    assert!(out.status.success(), "{}", output_text(&out));
    assert!(
        home.join(format!("{tag}-dstjit-jit-linux-x64.zip")).is_file(),
        "tag cache file missing"
    );
    assert!(
        !home.join("dstjit-jit-linux-x64.zip").exists(),
        "default cache should not be written for --tag"
    );

    // sha 校验失败：报错且不落缓存。
    let bad_home = temp.0.join("bad-home");
    let bad_server = temp.0.join("bad-server");
    fs::create_dir_all(&bad_server).unwrap();
    fs::create_dir_all(bad_server.join("bin64")).unwrap();
    let entry = bad_server.join("bin64").join(ENTRY);
    fs::write(&entry, b"ORIGINAL").unwrap();
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
    let bad_zip = jit_zip(&version, "bad");
    mock.route("/assets/dstjit-jit-linux-x64.zip", 200, bad_zip);
    mock.route(
        "/assets/SHA256SUMS",
        200,
        format!("{}  dstjit-jit-linux-x64.zip\n", "0".repeat(64)).into_bytes(),
    );
    mock.route(
        API_LATEST,
        200,
        release_json(
            &mock.base,
            &tag,
            &["dstjit-jit-linux-x64.zip", "SHA256SUMS"],
        ),
    );
    let bad = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &bad_home,
    )
    .args(["install", "--dir", bad_server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(!bad.status.success(), "{}", output_text(&bad));
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(stderr.contains("sha256"), "{stderr}");
    assert!(
        !bad_home.join("dstjit-jit-linux-x64.zip").exists(),
        "sha mismatch must not leave cache file"
    );
}

#[test]
fn install_auth_header_and_http_errors() {
    let temp = TempDir::new("install-auth");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    let server = make_server(&temp.0);
    let version = current_version(Path::new(env!("CARGO_BIN_EXE_dstjit")));
    let zip = jit_zip(&version, "auth");
    publish_release(
        &mock,
        &format!("v{version}"),
        &[("dstjit-jit-linux-x64.zip", zip)],
        true,
    );

    let out = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .env("GITHUB_TOKEN", "secret-token")
    .args(["install", "--dir", server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(out.status.success(), "{}", output_text(&out));
    let requests = mock.requests();
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer secret-token")),
        "requests={requests:?}"
    );

    // 401 且无 token：提示私有仓库需 token。
    let err_mock = MockServer::new();
    err_mock.route(
        API_LATEST,
        401,
        b"{\"message\":\"Requires authentication\"}".to_vec(),
    );
    let err_home = temp.0.join("err-home");
    let err_server = temp.0.join("err-server");
    fs::create_dir_all(&err_server).unwrap();
    fs::create_dir_all(err_server.join("bin64")).unwrap();
    fs::write(err_server.join("bin64").join(ENTRY), b"ORIGINAL").unwrap();
    let err = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &err_mock,
        &err_home,
    )
    .args(["install", "--dir", err_server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(!err.status.success(), "{}", output_text(&err));
    let stderr = String::from_utf8_lossy(&err.stderr);
    assert!(stderr.contains("401"), "{stderr}");
    assert!(stderr.contains("token"), "{stderr}");
    assert!(stderr.contains("GITHUB_TOKEN"), "{stderr}");

    // 404：同样提示私有仓库 token。
    err_mock.route(API_LATEST, 404, b"{\"message\":\"Not Found\"}".to_vec());
    let err404 = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &err_mock,
        &err_home,
    )
    .args(["install", "--dir", err_server.to_str().unwrap()])
    .output()
    .unwrap();
    assert!(!err404.status.success(), "{}", output_text(&err404));
    let stderr = String::from_utf8_lossy(&err404.stderr);
    assert!(stderr.contains("404"), "{stderr}");
    assert!(stderr.contains("token"), "{stderr}");
}

#[test]
fn update_check_reports_current_latest_and_jit_cache() {
    let temp = TempDir::new("update-check");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let bin = Path::new(env!("CARGO_BIN_EXE_dstjit"));
    let current = current_version(bin);
    let newer = different_version(&current);
    let newer_tag = format!("v{newer}");
    publish_release(
        &mock,
        &newer_tag,
        &[
            ("dstjit-jit-linux-x64.zip", jit_zip(&newer, "new")),
            ("dstjit-cli-linux-x64.zip", make_zip(&[])),
        ],
        true,
    );

    let out = dstjit_command(bin, &mock, &home)
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["current"], current, "{value}");
    assert_eq!(value["latest"], newer, "{value}");
    assert_eq!(value["update_available"], true, "{value}");
    assert!(value["jit"].is_null(), "{value}");
    assert!(
        mock.asset_requests().is_empty(),
        "--check must not download assets"
    );

    // --jit --check：缓存 VERSION 与 latest 对比。
    fs::write(
        home.join("dstjit-jit-linux-x64.zip"),
        jit_zip(&current, "cached"),
    )
    .unwrap();
    let out = dstjit_command(bin, &mock, &home)
        .args(["update", "--check", "--jit", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["jit"]["cached"], true, "{value}");
    assert_eq!(value["jit"]["version"], current, "{value}");
    assert_eq!(value["jit"]["differs"], true, "{value}");
    assert!(
        mock.asset_requests().is_empty(),
        "--jit --check must not download assets"
    );

    fs::write(
        home.join("dstjit-jit-linux-x64.zip"),
        jit_zip(&newer, "cached-new"),
    )
    .unwrap();
    let out = dstjit_command(bin, &mock, &home)
        .args(["update", "--check", "--jit", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["jit"]["version"], newer, "{value}");
    assert_eq!(value["jit"]["differs"], false, "{value}");

    // 同版本：update_available=false。
    let same_tag = format!("v{current}");
    publish_release(
        &mock,
        &same_tag,
        &[("dstjit-jit-linux-x64.zip", jit_zip(&current, "same"))],
        true,
    );
    let out = dstjit_command(bin, &mock, &home)
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["latest"], current, "{value}");
    assert_eq!(value["update_available"], false, "{value}");
}

#[test]
fn update_self_replaces_binary_and_reports_up_to_date() {
    let temp = TempDir::new("update-self");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    let bin = Path::new(env!("CARGO_BIN_EXE_dstjit"));
    let current = current_version(bin);
    let newer = different_version(&current);

    let copy_dir = temp.0.join("bin");
    fs::create_dir_all(&copy_dir).unwrap();
    let copy = copy_dir.join("dstjit");
    fs::copy(bin, &copy).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o755)).unwrap();
    let old_requests: usize = 0;

    let new_script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"dstjit {newer} (newcommit)\"; exit 0; fi\nexit 0\n"
    );
    let cli_zip = make_zip(&[
        ("dstjit", new_script.into_bytes(), 0o755),
        (
            "VERSION",
            format!("version={newer}\ncommit=newcommit\n").into_bytes(),
            0o644,
        ),
    ]);
    publish_release(
        &mock,
        &format!("v{newer}"),
        &[("dstjit-cli-linux-x64.zip", cli_zip)],
        true,
    );

    let out = dstjit_command(&copy, &mock, &home)
        .args(["update", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["current"], current, "{value}");
    assert_eq!(value["latest"], newer, "{value}");
    assert_eq!(value["updated"], true, "{value}");
    assert_eq!(
        value["path"].as_str().unwrap(),
        copy.to_str().unwrap(),
        "{value}"
    );
    assert!(mock.request_count() > old_requests);
    assert!(
        mock.asset_requests()
            .iter()
            .any(|request| request.path == "/assets/dstjit-cli-linux-x64.zip"),
        "cli zip was not downloaded"
    );

    let version_out = Command::new(&copy).arg("--version").output().unwrap();
    assert!(version_out.status.success());
    let version_text = String::from_utf8_lossy(&version_out.stdout);
    assert!(
        version_text.contains(&newer),
        "version after update: {version_text}"
    );
    let mode = fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "replacement lost executable mode");

    // 已是最新且非 --force：updated=false 且不下载。
    let same_tag = format!("v{current}");
    publish_release(
        &mock,
        &same_tag,
        &[("dstjit-cli-linux-x64.zip", make_zip(&[]))],
        true,
    );
    let before = mock.request_count();
    let out = dstjit_command(bin, &mock, &home)
        .args(["update", "--json"])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["updated"], false, "{value}");
    assert_eq!(value["latest"], current, "{value}");
    let new_requests = &mock.requests()[before..];
    assert!(
        new_requests
            .iter()
            .all(|request| !request.path.starts_with("/assets/")),
        "up-to-date update downloaded assets: {new_requests:?}"
    );
}

#[test]
fn update_jit_downloads_and_updates_server_libs() {
    let temp = TempDir::new("update-jit");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    let server = make_server(&temp.0);
    let bin = Path::new(env!("CARGO_BIN_EXE_dstjit"));
    let current = current_version(bin);
    let same_tag = format!("v{current}");

    // 先用本地 release 把 v1 文件装进服务器。
    let local = temp.0.join("local-v1");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("libInjector.so"), b"shim-v1").unwrap();
    fs::write(local.join("libdstjit_host.so"), b"host-v1").unwrap();
    fs::write(local.join("libluajit-p1a-p4-p6a.so"), b"luajit-v1").unwrap();
    fs::write(local.join("liblua51ref-gcc9.so"), b"lua51ref-v1").unwrap();
    fs::write(
        local.join("signatures_server.json"),
        sig_json("0123456789abcdef"),
    )
    .unwrap();
    let installed = dstjit_command(bin, &mock, &home)
        .args([
            "install",
            "--dir",
            server.to_str().unwrap(),
            "--from",
            local.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(installed.status.success(), "{}", output_text(&installed));
    let lib = server.join("bin64/lib64/dstjit");
    let before_hash = sha256_hex(&fs::read(lib.join("libInjector.so")).unwrap());
    assert_eq!(before_hash, sha256_hex(b"shim-v1"));

    // 新 jit zip；release tag 与当前 CLI 相同，只验证 --jit 更新路径。
    let v2_zip = jit_zip(&current, "v2");
    publish_release(
        &mock,
        &same_tag,
        &[("dstjit-jit-linux-x64.zip", v2_zip.clone())],
        true,
    );

    // 用测试副本执行 update，避免替换真正的测试二进制。
    let copy_dir = temp.0.join("bin");
    fs::create_dir_all(&copy_dir).unwrap();
    let copy = copy_dir.join("dstjit");
    fs::copy(bin, &copy).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o755)).unwrap();

    let out = dstjit_command(&copy, &mock, &home)
        .env("GITHUB_TOKEN", "jit-token")
        .args([
            "update",
            "--jit",
            "--dir",
            server.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    let value = stdout_json(&out);
    assert_eq!(value["updated"], false, "{value}");
    assert_eq!(value["jit"]["updated"], true, "{value}");
    assert_eq!(value["jit"]["installed"], true, "{value}");
    assert_eq!(value["jit"]["version"], current, "{value}");
    assert_eq!(
        value["jit"]["dir"].as_str().unwrap(),
        server.to_str().unwrap(),
        "{value}"
    );
    assert_eq!(
        fs::read(home.join("dstjit-jit-linux-x64.zip")).unwrap(),
        v2_zip
    );
    let after_hash = sha256_hex(&fs::read(lib.join("libInjector.so")).unwrap());
    assert_ne!(before_hash, after_hash, "installed libInjector unchanged");
    assert_eq!(fs::read(lib.join("libInjector.so")).unwrap(), b"shim-v2");
    assert_eq!(
        fs::read(lib.join("libdstjit_host.so")).unwrap(),
        b"host-v2"
    );
    assert_eq!(
        fs::read(lib.join("libluajit-p1a-p4-p6a.so")).unwrap(),
        b"luajit-v2"
    );
    assert_eq!(
        fs::read(lib.join("liblua51ref-gcc9.so")).unwrap(),
        b"lua51ref-v2"
    );
    let requests = mock.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer jit-token")),
        "requests={requests:?}"
    );
}

#[test]
fn update_jit_missing_dir_fails_before_network() {
    let temp = TempDir::new("update-jit-missing");
    let mock = MockServer::new();
    let home = temp.0.join("home");
    let missing = temp.0.join("does-not-exist");
    let out = dstjit_command(
        Path::new(env!("CARGO_BIN_EXE_dstjit")),
        &mock,
        &home,
    )
    .args([
        "update",
        "--jit",
        "--dir",
        missing.to_str().unwrap(),
        "--json",
    ])
    .output()
    .unwrap();
    assert!(!out.status.success(), "{}", output_text(&out));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("服务器目录不存在"), "{stderr}");
    assert_eq!(mock.request_count(), 0, "must fail before network");
}
