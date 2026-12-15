//! console51：API Token（SQLite）、serve 全局/工程 git 配置、git-http-backend
//! 鉴权与真实 git clone/push。

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
            "dstjit-c51-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("server/bin64/lib64/dstjit")).unwrap();
        fs::create_dir_all(root.join("saves")).unwrap();
        Self { root }
    }

    fn server(&self) -> PathBuf {
        self.root.join("server")
    }

    fn saves_root(&self) -> PathBuf {
        self.root.join("saves")
    }

    fn lib(&self) -> PathBuf {
        self.server().join("bin64/lib64/dstjit")
    }

    fn db_path(&self) -> PathBuf {
        self.lib().join("serve.sqlite3")
    }

    fn isolated_env(&self) -> Vec<(String, String)> {
        let home = self.root.join("home");
        fs::create_dir_all(&home).unwrap();
        let global = self.root.join("gitconfig");
        vec![
            ("HOME".to_string(), home.to_string_lossy().into_owned()),
            (
                "GIT_CONFIG_GLOBAL".to_string(),
                global.to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
        ]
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
    fn spawn(fixture: &Fixture, envs: &[(String, String)]) -> Self {
        let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
        let mut command = Command::new(env!("CARGO_BIN_EXE_dstjit"));
        command
            .arg("serve")
            .arg("--dir")
            .arg(fixture.server())
            .arg("--saves-root")
            .arg(fixture.saves_root())
            .arg("--bind")
            .arg(addr.to_string())
            .env_remove("DSTJIT_BIN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (key, value) in envs {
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
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                panic!("serve exited early: {status:?}");
            }
            if let Ok((200, _, _)) = http_raw(self.addr, "GET", "/api/health", &[], &[]) {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
        panic!("serve did not become ready on {}", self.addr);
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, HashMap<String, String>, Vec<u8>) {
        http_raw(self.addr, method, path, headers, body)
            .unwrap_or_else(|error| panic!("HTTP {method} {path}: {error}"))
    }

    fn json_req(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> (u16, HashMap<String, String>, Value) {
        let bytes = body
            .map(|value| value.to_string().into_bytes())
            .unwrap_or_default();
        let (status, headers, raw) = self.request(
            method,
            path,
            &[("Content-Type", "application/json")],
            &bytes,
        );
        let value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        (status, headers, value)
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

fn http_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<(u16, HashMap<String, String>, Vec<u8>)> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    stream.set_write_timeout(Some(Duration::from_secs(120)))?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT" | "PATCH") {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> std::io::Result<(u16, HashMap<String, String>, Vec<u8>)> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|pos| (pos, 4))
        .or_else(|| {
            raw.windows(2)
                .position(|window| window == b"\n\n")
                .map(|pos| (pos, 2))
        })
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no header end"))?;
    let head = String::from_utf8_lossy(&raw[..split.0]).into_owned();
    let mut lines = head.split('\n');
    let status_line = lines.next().unwrap_or_default().trim_end_matches('\r');
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|text| text.parse::<u16>().ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad status"))?;
    let mut headers = HashMap::new();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let mut body = raw[split.0 + split.1..].to_vec();
    if headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        body = dechunk(&body);
    }
    Ok((status, headers, body))
}

fn dechunk(mut input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = input.windows(2).position(|window| window == b"\r\n") else {
            break;
        };
        let size_text = String::from_utf8_lossy(&input[..pos]);
        let size = usize::from_str_radix(
            size_text.split(';').next().unwrap_or("").trim(),
            16,
        )
        .unwrap_or(0);
        input = &input[pos + 2..];
        if size == 0 {
            break;
        }
        let take = size.min(input.len());
        out.extend_from_slice(&input[..take]);
        input = input.get(take + 2..).unwrap_or(&[]);
    }
    out
}

fn b64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn assert_unix_secs(value: i64, label: &str) {
    assert!(
        (1_600_000_000..=2_000_000_000).contains(&value),
        "{label} must be Unix seconds (~1.7e9), got {value}"
    );
}

fn git(args: &[&str], cwd: Option<&Path>, envs: &[(String, String)]) -> Output {
    let mut command = Command::new("git");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run git")
}

#[test]
fn tokens_api_crud_hash_permissions_and_db_schema() {
    let fixture = Fixture::new("tokens");
    let envs = fixture.isolated_env();
    let serve = Serve::spawn(&fixture, &envs);

    let (status, _, value) = serve.json_req("GET", "/api/tokens", None);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["tokens"], json!([]));

    let (status, _, created) =
        serve.json_req("POST", "/api/tokens", Some(&json!({"name": "  laptop  "})));
    assert_eq!(status, 201, "{created}");
    let token = created["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("dst_"), "{token}");
    assert_eq!(token.len(), 68, "{token}");
    assert_eq!(created["name"], "laptop");
    assert!(created["id"].as_str().is_some_and(|id| !id.is_empty()));
    let created_at = created["created_at"].as_i64().expect("created_at");
    assert_unix_secs(created_at, "created_at");
    assert!(created.get("hash").is_none(), "{created}");

    // 明文不落库，只存 SHA-256 hex；文件权限 0600；schema 完整。
    let db_path = fixture.db_path();
    let meta = fs::metadata(&db_path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let (id, hash, db_created_at, last_used): (String, String, i64, Option<i64>) = conn
        .query_row(
            "SELECT id, hash, created_at, last_used_at FROM api_tokens WHERE name = 'laptop'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(hash, sha256_hex(&token));
    assert_eq!(db_created_at, created_at);
    assert_unix_secs(db_created_at, "db created_at");
    assert_eq!(last_used, None);
    assert_eq!(created["id"].as_str().unwrap(), id);
    for table in [
        "api_tokens",
        "serve_settings",
        "schedules",
        "modqueue_pending",
        "modqueue_recent",
        "modqueue_stats",
        "mod_icons",
    ] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "missing table {table}");
    }
    drop(conn);
    for path in [
        db_path.clone(),
        PathBuf::from(format!("{}-wal", db_path.display())),
    ] {
        if let Ok(bytes) = fs::read(&path) {
            assert!(
                !bytes
                    .windows(token.len())
                    .any(|window| window == token.as_bytes()),
                "plaintext token leaked in {}",
                path.display()
            );
        }
    }

    // 重名拒绝；非法名称 400。
    let (status, _, duplicate) =
        serve.json_req("POST", "/api/tokens", Some(&json!({"name": "laptop"})));
    assert_eq!(status, 409, "{duplicate}");
    for bad in [
        json!({}),
        json!({"name": ""}),
        json!({"name": "   "}),
        json!({"name": "a\nb"}),
        json!({"name": "a\0b"}),
        json!({"name": "x".repeat(65)}),
        json!({"name": 123}),
    ] {
        let (status, _, body) = serve.json_req("POST", "/api/tokens", Some(&bad));
        assert_eq!(status, 400, "{bad} -> {body}");
    }

    // 第二个 token：列表按 created_at 降序、无 hash。
    let (status, _, second) =
        serve.json_req("POST", "/api/tokens", Some(&json!({"name": "desktop"})));
    assert_eq!(status, 201, "{second}");
    let second_created_at = second["created_at"].as_i64().expect("second created_at");
    assert_unix_secs(second_created_at, "second created_at");
    assert!(second_created_at > created_at, "{second_created_at} vs {created_at}");
    let (status, _, listed) = serve.json_req("GET", "/api/tokens", None);
    assert_eq!(status, 200, "{listed}");
    let tokens = listed["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 2, "{listed}");
    assert_eq!(tokens[0]["name"], "desktop");
    assert_eq!(tokens[1]["name"], "laptop");
    for entry in tokens {
        assert!(entry.get("hash").is_none(), "{entry}");
        assert!(entry.get("last_used_at").is_some(), "{entry}");
        assert_unix_secs(
            entry["created_at"].as_i64().expect("list created_at"),
            "list created_at",
        );
    }

    // 删除不存在 404；删除后吊销。
    let (status, _, missing) = serve.json_req("DELETE", "/api/tokens/tok_missing", None);
    assert_eq!(status, 404, "{missing}");
    let (status, _, deleted) =
        serve.json_req("DELETE", &format!("/api/tokens/{}", second["id"].as_str().unwrap()), None);
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(deleted["ok"], true);
    let (status, _, listed) = serve.json_req("GET", "/api/tokens", None);
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["tokens"].as_array().unwrap().len(), 1);

    // 重启后 token 仍在。
    drop(serve);
    let restarted = Serve::spawn(&fixture, &envs);
    let (status, _, listed) = restarted.json_req("GET", "/api/tokens", None);
    assert_eq!(status, 200, "{listed}");
    let tokens = listed["tokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["name"], "laptop");
}

#[test]
fn git_global_and_project_config_api() {
    let fixture = Fixture::new("gitconfig");
    let envs = fixture.isolated_env();
    let serve = Serve::spawn(&fixture, &envs);

    let (status, _, value) = serve.json_req("GET", "/api/git/global-config", None);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value, json!({"name": "", "email": ""}));

    let (status, _, value) = serve.json_req(
        "PUT",
        "/api/git/global-config",
        Some(&json!({"name": "  Alice  ", "email": " alice@example.test "})),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(
        value,
        json!({"name": "Alice", "email": "alice@example.test"})
    );

    // 只改 name，email 保留。
    let (status, _, value) = serve.json_req(
        "PUT",
        "/api/git/global-config",
        Some(&json!({"name": "Bob"})),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(
        value,
        json!({"name": "Bob", "email": "alice@example.test"})
    );

    // 空串清除。
    let (status, _, value) = serve.json_req(
        "PUT",
        "/api/git/global-config",
        Some(&json!({"name": "", "email": ""})),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value, json!({"name": "", "email": ""}));

    for bad in [
        json!({"name": "x".repeat(101)}),
        json!({"email": "x".repeat(201)}),
        json!({"name": "a\nb"}),
        json!({"email": "a\0b"}),
        json!({"name": 1}),
    ] {
        let (status, _, body) = serve.json_req("PUT", "/api/git/global-config", Some(&bad));
        assert_eq!(status, 400, "{bad} -> {body}");
    }

    // 设置全局，再创建工程：API 应把全局值拼进 --git-name/--git-email。
    let (status, _, _) = serve.json_req(
        "PUT",
        "/api/git/global-config",
        Some(&json!({"name": "Global Name", "email": "global@example.test"})),
    );
    assert_eq!(status, 200);

    let (status, _, created) =
        serve.json_req("POST", "/api/dev/projects", Some(&json!({"folder": "gitdemo"})));
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["git"]["initialized"], true, "{created}");
    assert_eq!(
        created["git"]["local"],
        json!({"name": "Global Name", "email": "global@example.test"}),
        "{created}"
    );
    let repo = fixture.server().join("dev_mods/gitdemo");
    assert_eq!(
        String::from_utf8_lossy(
            &git(&["config", "--local", "--get", "user.name"], Some(&repo), &envs).stdout
        )
        .trim(),
        "Global Name"
    );

    // 自定义 gitName/gitEmail 优先。
    let (status, _, custom) = serve.json_req(
        "POST",
        "/api/dev/projects",
        Some(&json!({
            "folder": "custom_git",
            "gitName": "Custom Name",
            "gitEmail": "custom@example.test"
        })),
    );
    assert_eq!(status, 201, "{custom}");
    assert_eq!(
        custom["git"]["local"],
        json!({"name": "Custom Name", "email": "custom@example.test"})
    );

    // 显式空自定义：不设 local，提交走 fallback（隔离环境无 global git）。
    let (status, _, fallback) = serve.json_req(
        "POST",
        "/api/dev/projects",
        Some(&json!({
            "folder": "fallback_git",
            "gitName": "",
            "gitEmail": ""
        })),
    );
    assert_eq!(status, 201, "{fallback}");
    assert_eq!(
        fallback["git"]["local"],
        json!({"name": "", "email": ""}),
        "{fallback}"
    );
    let fallback_repo = fixture.server().join("dev_mods/fallback_git");
    let author = git(&["log", "-1", "--format=%an <%ae>"], Some(&fallback_repo), &envs);
    assert_eq!(
        String::from_utf8_lossy(&author.stdout).trim(),
        "dstjit <dstjit@local>"
    );

    // 工程级 git-config：读 local/global/effective。
    let (status, _, cfg) = serve.json_req("GET", "/api/dev/projects/gitdemo/git-config", None);
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(cfg["folder"], "gitdemo");
    assert_eq!(
        cfg["local"],
        json!({"name": "Global Name", "email": "global@example.test"})
    );
    assert_eq!(
        cfg["global"],
        json!({"name": "Global Name", "email": "global@example.test"})
    );
    assert_eq!(
        cfg["effective"],
        json!({"name": "Global Name", "email": "global@example.test"})
    );

    // 写 repo-local：只改 name；空串清除 email 后 effective 回退 global。
    let (status, _, cfg) = serve.json_req(
        "PUT",
        "/api/dev/projects/gitdemo/git-config",
        Some(&json!({"name": "Local Only"})),
    );
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(cfg["local"]["name"], "Local Only");
    assert_eq!(cfg["effective"]["name"], "Local Only");
    assert_eq!(cfg["effective"]["email"], "global@example.test");

    let (status, _, cfg) = serve.json_req(
        "PUT",
        "/api/dev/projects/gitdemo/git-config",
        Some(&json!({"email": ""})),
    );
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(cfg["local"]["email"], "");
    assert_eq!(cfg["effective"]["email"], "global@example.test");
    assert_eq!(cfg["global"]["email"], "global@example.test");

    // useGlobal 把全局写回 local。
    let (status, _, cfg) = serve.json_req(
        "PUT",
        "/api/dev/projects/gitdemo/git-config",
        Some(&json!({"useGlobal": true})),
    );
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(
        cfg["local"],
        json!({"name": "Global Name", "email": "global@example.test"})
    );

    // null 清除对应键。
    let (status, _, cfg) = serve.json_req(
        "PUT",
        "/api/dev/projects/gitdemo/git-config",
        Some(&json!({"name": null, "email": null})),
    );
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(cfg["local"], json!({"name": "", "email": ""}));
    assert_eq!(
        cfg["effective"],
        json!({"name": "Global Name", "email": "global@example.test"})
    );

    // 非法输入与错误工程。
    for bad in [
        json!({"name": "x".repeat(101)}),
        json!({"name": "a\nb"}),
        json!({"useGlobal": "yes"}),
        json!({"name": 1}),
    ] {
        let (status, _, body) =
            serve.json_req("PUT", "/api/dev/projects/gitdemo/git-config", Some(&bad));
        assert_eq!(status, 400, "{bad} -> {body}");
    }
    let (status, _, body) = serve.json_req("GET", "/api/dev/projects/missing/git-config", None);
    assert_eq!(status, 404, "{body}");
    let non_git = fixture.server().join("dev_mods/not_a_repo");
    fs::create_dir_all(&non_git).unwrap();
    fs::write(non_git.join("modinfo.lua"), "name = \"x\"\n").unwrap();
    let (status, _, body) = serve.json_req("GET", "/api/dev/projects/not_a_repo/git-config", None);
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().contains("git"), "{body}");

    // 重启后全局/工程配置保留，且 dstjit.json 未被写入新配置。
    drop(serve);
    let restarted = Serve::spawn(&fixture, &envs);
    let (status, _, global) = restarted.json_req("GET", "/api/git/global-config", None);
    assert_eq!(status, 200, "{global}");
    assert_eq!(
        global,
        json!({"name": "Global Name", "email": "global@example.test"})
    );
    let (status, _, cfg) = restarted.json_req("GET", "/api/dev/projects/custom_git/git-config", None);
    assert_eq!(status, 200, "{cfg}");
    assert_eq!(
        cfg["local"],
        json!({"name": "Custom Name", "email": "custom@example.test"})
    );
    assert!(
        !fixture.lib().join("dstjit.json").exists(),
        "serve git config must not go into dstjit.json"
    );
}

#[test]
fn git_http_auth_clone_push_and_dirty_rejection() {
    let fixture = Fixture::new("githttp");
    let envs = fixture.isolated_env();
    let serve = Serve::spawn(&fixture, &envs);

    let (status, _, created) = serve.json_req(
        "POST",
        "/api/dev/projects",
        Some(&json!({
            "folder": "gitdemo",
            "gitName": "Server User",
            "gitEmail": "server@example.test"
        })),
    );
    assert_eq!(status, 201, "{created}");
    let initial_commit = created["git"]["commit"].as_str().unwrap().to_string();
    let repo = fixture.server().join("dev_mods/gitdemo");

    // 磁盘核对：branch main、初始提交、receivepack / denyCurrentBranch。
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(&repo), &envs);
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "main");
    let log = git(&["log", "--oneline"], Some(&repo), &envs);
    let log_text = String::from_utf8_lossy(&log.stdout);
    assert!(log_text.contains(&initial_commit[..7]), "{log_text}");
    assert!(log_text.contains("init: gitdemo"), "{log_text}");
    let receivepack = git(
        &["config", "--local", "--get", "http.receivepack"],
        Some(&repo),
        &envs,
    );
    assert_eq!(String::from_utf8_lossy(&receivepack.stdout).trim(), "true");

    let (status, _, created_token) =
        serve.json_req("POST", "/api/tokens", Some(&json!({"name": "git-client"})));
    assert_eq!(status, 201, "{created_token}");
    let token = created_token["token"].as_str().unwrap().to_string();
    let token_id = created_token["id"].as_str().unwrap().to_string();

    let refs_path = "/git/gitdemo/info/refs?service=git-upload-pack";
    // 无 auth → 401 + WWW-Authenticate。
    let (status, headers, _) = serve.request("GET", refs_path, &[], &[]);
    assert_eq!(status, 401);
    assert_eq!(
        headers.get("www-authenticate").map(String::as_str),
        Some("Basic realm=\"dstjit\"")
    );
    // 错误 Bearer / Basic → 401。
    let (status, headers, _) = serve.request(
        "GET",
        refs_path,
        &[("Authorization", "Bearer dst_wrong")],
        &[],
    );
    assert_eq!(status, 401);
    assert!(headers.contains_key("www-authenticate"));
    let bad_basic = format!("Basic {}", b64(b"user:dst_wrong"));
    let (status, _, _) = serve.request("GET", refs_path, &[("Authorization", &bad_basic)], &[]);
    assert_eq!(status, 401);

    // Basic user:token → 200 + Git Smart HTTP 头。
    let basic = format!("Basic {}", b64(format!("user:{token}").as_bytes()));
    let (status, headers, body) = serve.request("GET", refs_path, &[("Authorization", &basic)], &[]);
    assert_eq!(status, 200);
    assert!(
        body.starts_with(b"001e# service=git-upload-pack"),
        "body head: {:?}",
        String::from_utf8_lossy(&body[..body.len().min(80)])
    );
    assert!(
        headers
            .get("content-type")
            .is_some_and(|value| value.contains("application/x-git-upload-pack-advertisement")),
        "{headers:?}"
    );
    assert!(!headers.contains_key("www-authenticate"));

    // Basic token:anything 与 Bearer token 也可。
    let basic_user_token = format!("Basic {}", b64(format!("{token}:anything").as_bytes()));
    let (status, _, body) = serve.request(
        "GET",
        refs_path,
        &[("Authorization", &basic_user_token)],
        &[],
    );
    assert_eq!(status, 200);
    assert!(body.starts_with(b"001e# service=git-upload-pack"));
    let bearer = format!("Bearer {token}");
    let (status, _, body) = serve.request("GET", refs_path, &[("Authorization", &bearer)], &[]);
    assert_eq!(status, 200);
    assert!(body.starts_with(b"001e# service=git-upload-pack"));

    // 成功调用后 last_used_at 被更新。
    let (status, _, listed) = serve.json_req("GET", "/api/tokens", None);
    assert_eq!(status, 200, "{listed}");
    let entry = listed["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == token_id)
        .unwrap();
    let last_used_at = entry["last_used_at"].as_i64().expect("last_used_at");
    assert_unix_secs(last_used_at, "last_used_at");
    let conn = rusqlite::Connection::open(&fixture.db_path()).unwrap();
    let db_last_used: Option<i64> = conn
        .query_row(
            "SELECT last_used_at FROM api_tokens WHERE id = ?1",
            [&token_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_unix_secs(db_last_used.expect("db last_used_at"), "db last_used_at");

    // 真实 git clone（带 token）。
    let port = serve.addr.port();
    let clone_dir = fixture.root.join("clone");
    let url = format!("http://user:{token}@127.0.0.1:{port}/git/gitdemo");
    let cloned = git(&["clone", &url, clone_dir.to_str().unwrap()], None, &envs);
    assert!(
        cloned.status.success(),
        "clone failed: {}",
        String::from_utf8_lossy(&cloned.stderr)
    );
    let cl = git(&["log", "--oneline"], Some(&clone_dir), &envs);
    assert!(
        String::from_utf8_lossy(&cl.stdout).contains("init: gitdemo"),
        "{}",
        String::from_utf8_lossy(&cl.stdout)
    );

    // 无 token 的 clone 失败。
    let clone_anon = fixture.root.join("clone-anon");
    let anon_url = format!("http://127.0.0.1:{port}/git/gitdemo");
    let anon = git(
        &["clone", &anon_url, clone_anon.to_str().unwrap()],
        None,
        &envs,
    );
    assert!(!anon.status.success(), "anonymous clone must fail");
    assert!(
        !clone_anon.join(".git").exists(),
        "anonymous clone must not create repo"
    );

    // 提交并 push 到 updateInstead 工作区：服务端文件更新并产生新提交。
    fs::write(
        clone_dir.join("modmain.lua"),
        format!(
            "{}\n-- pushed from clone\n",
            fs::read_to_string(clone_dir.join("modmain.lua")).unwrap()
        ),
    )
    .unwrap();
    let add = git(&["add", "-A"], Some(&clone_dir), &envs);
    assert!(add.status.success());
    let commit = git(
        &[
            "-c",
            "user.name=Client User",
            "-c",
            "user.email=client@example.test",
            "commit",
            "-m",
            "push test",
        ],
        Some(&clone_dir),
        &envs,
    );
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    let pushed = git(&["push", "origin", "main"], Some(&clone_dir), &envs);
    assert!(
        pushed.status.success(),
        "push failed: {}",
        String::from_utf8_lossy(&pushed.stderr)
    );
    let server_modmain = fs::read_to_string(repo.join("modmain.lua")).unwrap();
    assert!(
        server_modmain.contains("-- pushed from clone"),
        "{server_modmain}"
    );
    let server_log = git(&["log", "--oneline"], Some(&repo), &envs);
    let server_log_text = String::from_utf8_lossy(&server_log.stdout);
    assert!(
        server_log_text.lines().count() >= 2,
        "server log: {server_log_text}"
    );
    let server_status = git(&["status", "--porcelain"], Some(&repo), &envs);
    assert!(
        String::from_utf8_lossy(&server_status.stdout).trim().is_empty(),
        "updateInstead should leave worktree clean"
    );

    // dirty 工作区：服务端直接改文件不提交，再 push 应被拒。
    fs::write(repo.join("modmain.lua"), "dirty local edit\n").unwrap();
    fs::write(
        clone_dir.join("modmain.lua"),
        format!("{}\n-- second push\n", fs::read_to_string(clone_dir.join("modmain.lua")).unwrap()),
    )
    .unwrap();
    let add2 = git(&["add", "-A"], Some(&clone_dir), &envs);
    assert!(add2.status.success());
    let commit2 = git(
        &[
            "-c",
            "user.name=Client User",
            "-c",
            "user.email=client@example.test",
            "commit",
            "-m",
            "second push",
        ],
        Some(&clone_dir),
        &envs,
    );
    assert!(commit2.status.success());
    let dirty_push = git(&["push", "origin", "main"], Some(&clone_dir), &envs);
    assert!(
        !dirty_push.status.success(),
        "dirty push must be rejected: {}",
        String::from_utf8_lossy(&dirty_push.stdout)
    );
    let dirty_stderr = String::from_utf8_lossy(&dirty_push.stderr).to_string();
    assert!(
        dirty_stderr.contains("unstaged")
            || dirty_stderr.contains("updateInstead")
            || dirty_stderr.contains("refusing"),
        "unexpected dirty push error: {dirty_stderr}"
    );

    // 无凭据 push 也应失败。
    let anon_push = git(
        &["push", &anon_url, "main"],
        Some(&clone_dir),
        &envs,
    );
    assert!(!anon_push.status.success(), "anonymous push must fail");
}

#[test]
fn legacy_state_migrates_to_sqlite_and_survives_restart() {
    let fixture = Fixture::new("legacy");
    for cluster in ["Cluster_Legacy", "Cluster_New"] {
        let master = fixture.saves_root().join(cluster).join("Master");
        fs::create_dir_all(&master).unwrap();
        fs::write(
            fixture.saves_root().join(cluster).join("cluster.ini"),
            "[GAMEPLAY]\nmax_players = 6\n",
        )
        .unwrap();
        fs::write(master.join("server.ini"), "[SHARD]\nis_master = true\n").unwrap();
    }
    let lib = fixture.lib();
    fs::create_dir_all(lib.join("modicons")).unwrap();
    fs::create_dir_all(fixture.server().join("mods/5001")).unwrap();
    let console_legacy = r#"{"active_cluster":"Cluster_Legacy"}"#;
    let schedules_legacy = r#"{"schedules":[{"id":"sch_0000abcd","name":"old task","type":"lua","cron":"0 4 * * *","enabled":true,"target":{"shard":"master"},"script":"c_save()","created_at":1,"updated_at":1,"next_run":null,"last_run":null}]}"#;
    let modqueue_legacy = r#"{"pending":[{"id":"101","action":"download","attempts":0}],"recent":[{"id":"102","action":"download","state":"failed","error":"boom","ended_at":123}],"stats":{"done":3,"failed":1}}"#;
    fs::write(lib.join("console.json"), console_legacy).unwrap();
    fs::write(lib.join("schedules.json"), schedules_legacy).unwrap();
    fs::write(lib.join("modqueue.json"), modqueue_legacy).unwrap();
    let legacy_png = vec![0x89u8, b'P', b'N', b'G', 1, 2, 3];
    fs::write(lib.join("modicons/5001.png"), &legacy_png).unwrap();
    fs::write(fixture.server().join("mods/5001/modicon.tex"), [7u8; 16]).unwrap();

    // 防止队列真的去下载：假 dstjit 只睡一会儿。
    let fake = fixture.root.join("fake-dstjit");
    fs::write(&fake, "#!/bin/sh\nprintf '{\"event\":\"start\"}\\n'\nsleep 5\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let mut envs = fixture.isolated_env();
    envs.push((
        "DSTJIT_BIN".to_string(),
        fake.to_string_lossy().into_owned(),
    ));

    let serve = Serve::spawn(&fixture, &envs);
    let (status, _, schedules) = serve.json_req("GET", "/api/schedules", None);
    assert_eq!(status, 200, "{schedules}");
    let list = schedules["schedules"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{schedules}");
    assert_eq!(list[0]["id"], "sch_0000abcd");
    assert_eq!(list[0]["name"], "old task");

    let (status, _, active) = serve.json_req("GET", "/api/saves/active", None);
    assert_eq!(status, 200, "{active}");
    assert_eq!(active["cluster"], "Cluster_Legacy");

    let (status, _, queue) = serve.json_req("GET", "/api/mods/queue", None);
    assert_eq!(status, 200, "{queue}");
    assert_eq!(queue["stats"]["done"], 3, "{queue}");
    assert_eq!(queue["stats"]["failed"], 1, "{queue}");
    assert!(
        queue["recent"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "102" && item["error"] == "boom"),
        "{queue}"
    );
    assert!(
        queue["running"]["id"] == "101"
            || queue["pending"]
                .as_array()
                .map(|pending| pending.iter().any(|item| item["id"] == "101"))
                .unwrap_or(false),
        "legacy pending 101 must be restored: {queue}"
    );

    // 迁移的图标缓存直接命中 SQLite，不写 modicons 目录。
    let (status, _, icon) = serve.request("GET", "/api/mods/5001/icon", &[], &[]);
    assert_eq!(status, 200);
    assert_eq!(icon, legacy_png);
    let icon_files: Vec<String> = lib
        .join("modicons")
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(icon_files, vec!["5001.png"], "no new icon files should be written");

    // 修改 active_cluster 后重启：应保留新值。
    let (status, _, applied) =
        serve.json_req("POST", "/api/saves/Cluster_New/apply", Some(&json!({})));
    assert_eq!(status, 200, "{applied}");
    assert_eq!(applied["active_cluster"], "Cluster_New");
    drop(serve);

    // 旧文件只能被读取，不能被改写。
    assert_eq!(fs::read_to_string(lib.join("console.json")).unwrap(), console_legacy);
    assert_eq!(fs::read_to_string(lib.join("schedules.json")).unwrap(), schedules_legacy);
    assert_eq!(fs::read_to_string(lib.join("modqueue.json")).unwrap(), modqueue_legacy);

    // 数据库参数与权限。
    let db_path = fixture.db_path();
    assert_eq!(
        fs::metadata(&db_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let journal: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    for expected in [
        "api_tokens",
        "mod_icons",
        "modqueue_pending",
        "modqueue_recent",
        "modqueue_running",
        "modqueue_stats",
        "schedules",
        "serve_migrations",
        "serve_settings",
    ] {
        assert!(tables.iter().any(|name| name == expected), "{tables:?}");
    }
    drop(conn);

    // 再启动：不重复导入、不覆盖新 active_cluster。
    let restarted = Serve::spawn(&fixture, &envs);
    let (status, _, schedules) = restarted.json_req("GET", "/api/schedules", None);
    assert_eq!(status, 200, "{schedules}");
    assert_eq!(schedules["schedules"].as_array().unwrap().len(), 1, "{schedules}");
    let (status, _, active) = restarted.json_req("GET", "/api/saves/active", None);
    assert_eq!(status, 200, "{active}");
    assert_eq!(active["cluster"], "Cluster_New");
    let (status, _, queue) = restarted.json_req("GET", "/api/mods/queue", None);
    assert_eq!(status, 200, "{queue}");
    assert_eq!(queue["stats"]["done"], 3, "{queue}");
    assert_eq!(queue["stats"]["failed"], 1, "{queue}");
    assert_eq!(fs::read_to_string(lib.join("console.json")).unwrap(), console_legacy);
    assert_eq!(fs::read_to_string(lib.join("schedules.json")).unwrap(), schedules_legacy);
}

#[test]
fn git_http_reports_missing_git_and_backend() {
    let fixture = Fixture::new("nogit");
    let nodir = fixture.root.join("nobin");
    fs::create_dir_all(&nodir).unwrap();
    let mut envs = fixture.isolated_env();
    envs.push(("PATH".to_string(), nodir.to_string_lossy().into_owned()));
    let serve = Serve::spawn(&fixture, &envs);
    let (status, _, created) =
        serve.json_req("POST", "/api/tokens", Some(&json!({"name": "nogit"})));
    assert_eq!(status, 201, "{created}");
    let bearer = format!("Bearer {}", created["token"].as_str().unwrap());
    let (status, _, body) = serve.request(
        "GET",
        "/git/demo/info/refs?service=git-upload-pack",
        &[("Authorization", &bearer)],
        &[],
    );
    assert_eq!(status, 500, "{body:?}");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("git http-backend"), "{text}");
    drop(serve);

    // git 在 PATH 里但 git-http-backend 不存在：git 自己报错，serve 透出 stderr。
    let fakebin = fixture.root.join("fakebin");
    fs::create_dir_all(&fakebin).unwrap();
    let fake_git = fakebin.join("git");
    fs::write(
        &fake_git,
        "#!/bin/sh\necho \"git: 'http-backend' is not a git command. See 'git --help'.\" >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&fake_git, fs::Permissions::from_mode(0o755)).unwrap();
    let mut envs = fixture.isolated_env();
    envs.push((
        "PATH".to_string(),
        fakebin.to_string_lossy().into_owned(),
    ));
    let serve = Serve::spawn(&fixture, &envs);
    let (status, _, body) = serve.request(
        "GET",
        "/git/demo/info/refs?service=git-upload-pack",
        &[("Authorization", &bearer)],
        &[],
    );
    assert_eq!(status, 500, "{body:?}");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("http-backend"), "{text}");
}
