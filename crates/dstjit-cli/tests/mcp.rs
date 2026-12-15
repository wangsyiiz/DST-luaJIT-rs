//! MCP（Streamable HTTP，`/mcp`）端到端用例：真实 `dstjit serve` 进程 + 假入口脚本。

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
const CLUSTER: &str = "Cluster_MCP";

static SERVE_SPAWN_LOCK: Mutex<()> = Mutex::new(());

fn ref_so() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DSTJIT_REF_SO").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so"),
        PathBuf::from(
            "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so",
        ),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let fixture = Self::new_bare(label);
        fixture.add_cluster();
        fs::write(
            fixture
                .saves_root()
                .join(CLUSTER)
                .join("Master/modoverrides.lua"),
            "return {\n  [\"12345\"] = { enabled = true, configuration_options = {} },\n}\n",
        )
        .unwrap();
        fixture
    }

    fn new_bare(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dstjit-mcp-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self { root };
        fixture.build_skeleton();
        fixture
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

    fn build_skeleton(&self) {
        let server = self.server();
        let bin64 = server.join("bin64");
        fs::create_dir_all(&bin64).unwrap();
        let entry = bin64.join(ENTRY);
        fs::write(
            &entry,
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               echo \"$line\" >> \"$(dirname \"$DSTJIT_CONFIG\")/stdin.txt\"\n\
             done\n",
        )
        .unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();

        let mod_dir = server.join("mods/12345");
        fs::create_dir_all(&mod_dir).unwrap();
        fs::write(mod_dir.join("modinfo.lua"), "name = \"Test Mod\"\n").unwrap();
        fs::write(mod_dir.join("data.bin"), vec![0u8; 5000]).unwrap();
        fs::write(
            server.join("mods/dedicated_server_mods_setup.lua"),
            "ServerModSetup(\"12345\")\n",
        )
        .unwrap();

        let lib = self.lib();
        fs::create_dir_all(&lib).unwrap();
        fs::write(
            lib.join("dstjit.json"),
            "{\"mods_queue\":{\"retry\":0,\"idle_timeout_s\":2,\"max_duration_s\":5}}\n",
        )
        .unwrap();
    }

    fn add_cluster(&self) {
        let cluster = self.saves_root().join(CLUSTER);
        fs::create_dir_all(&cluster).unwrap();
        fs::write(
            cluster.join("cluster.ini"),
            "[GAMEPLAY]\nmax_players = 6\n",
        )
        .unwrap();
        for (shard, master) in [("Master", true), ("Caves", false)] {
            let dir = cluster.join(shard);
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("server.ini"),
                format!("[SHARD]\nis_master = {}\n", if master { "true" } else { "false" }),
            )
            .unwrap();
        }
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
    fn spawn(server: &Path, saves_root: &Path, extra: &[&str]) -> Self {
        Self::spawn_impl(
            Path::new(env!("CARGO_BIN_EXE_dstjit")),
            server,
            Some(saves_root),
            extra,
            &[],
            None,
        )
    }

    fn spawn_no_saves(server: &Path, extra: &[&str], envs: &[(&str, &str)]) -> Self {
        Self::spawn_impl(
            Path::new(env!("CARGO_BIN_EXE_dstjit")),
            server,
            None,
            extra,
            envs,
            None,
        )
    }

    fn spawn_impl(
        bin: &Path,
        server: &Path,
        saves_root: Option<&Path>,
        extra: &[&str],
        envs: &[(&str, &str)],
        port: Option<u16>,
    ) -> Self {
        let _guard = SERVE_SPAWN_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let port = port.unwrap_or_else(free_port);
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut command = Command::new(bin);
        command
            .arg("serve")
            .arg("--dir")
            .arg(server)
            .arg("--bind")
            .arg(addr.to_string())
            .env_remove("DSTJIT_BIN");
        if let Some(saves_root) = saves_root {
            command.arg("--saves-root").arg(saves_root);
        }
        command
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in envs {
            command.env(key, value);
        }
        if std::env::var_os("DSTJIT_REF_SO").is_none()
            && let Some(lib) = ref_so()
        {
            command.env("DSTJIT_REF_SO", lib);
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
            if let Ok((status, _)) = try_http(self.addr, "GET", "/api/health", None)
                && status == 200
            {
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
        body: &str,
    ) -> (u16, HashMap<String, String>, String) {
        http_request(self.addr, method, path, headers, body)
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

struct Mcp {
    serve: Serve,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    fn connect(serve: Serve) -> Self {
        let mut mcp = Self {
            serve,
            session: None,
            next_id: 1,
        };
        let (status, headers, response) = mcp.rpc(
            "initialize",
            Some(json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "mcp-test", "version": "0.1" },
            })),
        );
        assert_eq!(status, 200, "{response}");
        assert_eq!(response["result"]["serverInfo"]["name"], "dstjit");
        let session = headers
            .get("mcp-session-id")
            .cloned()
            .expect("initialize must return Mcp-Session-Id");
        assert!(!session.is_empty());
        mcp.session = Some(session);
        let (status, _, body) = mcp.post_raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        assert_eq!(status, 202);
        assert!(body.is_empty());
        mcp
    }

    fn post_raw(&self, body: &str) -> (u16, HashMap<String, String>, String) {
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ];
        if let Some(session) = &self.session {
            headers.push(("Mcp-Session-Id", session.as_str()));
        }
        self.serve.request("POST", "/mcp", &headers, body)
    }

    fn rpc(&mut self, method: &str, params: Option<Value>) -> (u16, HashMap<String, String>, Value) {
        let id = self.next_id;
        self.next_id += 1;
        let mut message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        });
        if let Some(params) = params {
            message["params"] = params;
        }
        let (status, headers, body) = self.post_raw(&message.to_string());
        let value = if body.trim().is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&body).unwrap_or_else(|error| {
                panic!("bad JSON-RPC response: {error}: {body}")
            })
        };
        (status, headers, value)
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let (status, _, response) = self.rpc(
            "tools/call",
            Some(json!({ "name": name, "arguments": arguments })),
        );
        assert_eq!(status, 200, "{response}");
        assert!(
            response.get("error").is_none(),
            "unexpected JSON-RPC error: {response}"
        );
        response["result"].clone()
    }

    fn tool_ok(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.call_tool(name, arguments);
        let text = tool_text(&result);
        assert_ne!(
            result.get("isError").and_then(Value::as_bool),
            Some(true),
            "{name} failed: {text}"
        );
        serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("{name} result is not JSON: {error}: {text}")
        })
    }

    fn tool_err(&mut self, name: &str, arguments: Value) -> String {
        let result = self.call_tool(name, arguments);
        assert_eq!(
            result.get("isError").and_then(Value::as_bool),
            Some(true),
            "{name} should fail: {result}"
        );
        tool_text(&result)
    }
}

fn tool_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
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
    let (status, _, body) = parse_response_bytes(&response);
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, HashMap<String, String>, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("connect {addr}: {error}"));
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (key, value) in headers {
        request.push_str(&format!("{key}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let (status, headers, body) = parse_response_bytes(&response);
    (
        status,
        headers,
        String::from_utf8_lossy(&body).into_owned(),
    )
}

fn parse_response_bytes(bytes: &[u8]) -> (u16, HashMap<String, String>, Vec<u8>) {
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
    let mut map = HashMap::new();
    for line in header_text.lines().skip(1) {
        if let Some((key, value)) = line.split_once(':') {
            map.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let body = &bytes[split + 4..];
    let chunked = header_text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let body = if chunked {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    (status, map, body)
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

/// 读取 GET /mcp 的 SSE 响应头与首段心跳，并确认连接在短暂等待后仍保持打开。
fn sse_probe(
    addr: SocketAddr,
    headers: &[(&str, &str)],
) -> (u16, HashMap<String, String>, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("connect {addr}: {error}"));
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut request = format!(
        "GET /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\n"
    );
    for (key, value) in headers {
        request.push_str(&format!("{key}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                buffer.extend_from_slice(&chunk[..count]);
                if let Some(split) = buffer
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    && buffer.len() > split + 4
                {
                    break;
                }
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                break;
            }
            Err(error) => panic!("SSE read: {error}"),
        }
    }
    let split = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("SSE headers");
    let header_text = String::from_utf8_lossy(&buffer[..split]).into_owned();
    let status = header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("SSE status");
    let mut map = HashMap::new();
    for line in header_text.lines().skip(1) {
        if let Some((key, value)) = line.split_once(':') {
            map.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let body = String::from_utf8_lossy(&buffer[split + 4..]).into_owned();

    // 连接不应立即 EOF：200ms 内要么无数据（超时=仍打开），要么仍是心跳数据。
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut extra = [0u8; 64];
    match stream.read(&mut extra) {
        Ok(0) => panic!("SSE connection closed immediately"),
        Ok(_) => {}
        Err(error)
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
        Err(error) => panic!("SSE second read: {error}"),
    }
    drop(stream);
    (status, map, body)
}

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

fn read_queue_snapshot(mcp: &mut Mcp) -> Value {
    mcp.tool_ok("dst_mod_queue", json!({ "op": "status" }))
}

#[test]
fn mcp_protocol_initialize_ping_errors_and_tool_list() {
    let fixture = Fixture::new_bare("proto");
    let serve = Serve::spawn_no_saves(&fixture.server(), &["--mcp"], &[]);
    let mut mcp = Mcp::connect(serve);

    // protocolVersion：支持的两个回显，其它回 2025-03-26。
    let (status, headers, response) = mcp.rpc(
        "initialize",
        Some(json!({ "protocolVersion": "2024-11-05" })),
    );
    assert_eq!(status, 200);
    assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
    assert!(response["result"]["capabilities"]["tools"].is_object());
    assert_eq!(response["result"]["serverInfo"]["name"], "dstjit");
    assert!(headers.get("mcp-session-id").is_some());

    let (_, _, response) = mcp.rpc(
        "initialize",
        Some(json!({ "protocolVersion": "1999-01-01" })),
    );
    assert_eq!(response["result"]["protocolVersion"], "2025-03-26");

    let (status, _, response) = mcp.rpc("ping", Some(json!({})));
    assert_eq!(status, 200);
    assert_eq!(response["result"], json!({}));

    let (_, _, response) = mcp.rpc("unknown/method", None);
    assert_eq!(response["error"]["code"], -32601, "{response}");

    let (status, _, body) = mcp.post_raw("{not json");
    assert_eq!(status, 200);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["error"]["code"], -32700, "{parsed}");

    let (_, _, response) = mcp.rpc("tools/call", Some(json!({ "arguments": {} })));
    assert_eq!(response["error"]["code"], -32602, "{response}");

    let (_, _, response) = mcp.rpc(
        "tools/call",
        Some(json!({ "name": "dst_nope", "arguments": {} })),
    );
    assert_eq!(response["error"]["code"], -32602, "{response}");

    // GET /mcp：200 SSE 长连接（忽略 session / Last-Event-ID）；DELETE：200/204。
    let session = mcp.session.clone().expect("session id");
    let (status, headers, body) = sse_probe(
        mcp.serve.addr,
        &[
            ("Accept", "text/event-stream"),
            ("Mcp-Session-Id", session.as_str()),
            ("Last-Event-ID", "0"),
        ],
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers.get("content-type").map(String::as_str),
        Some("text/event-stream"),
        "{headers:?}"
    );
    assert_eq!(
        headers.get("cache-control").map(String::as_str),
        Some("no-store"),
        "{headers:?}"
    );
    assert_eq!(
        headers.get("connection").map(String::as_str),
        Some("keep-alive"),
        "{headers:?}"
    );
    assert!(body.contains(": ping"), "missing SSE heartbeat: {body:?}");
    let (status, _, _) = mcp.serve.request("DELETE", "/mcp", &[], "");
    assert!(status == 200 || status == 204, "DELETE status {status}");

    let (_, _, response) = mcp.rpc("tools/list", None);
    let tools = response["result"]["tools"].as_array().unwrap();
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    let mut expected = vec![
        "dst_status",
        "dst_metrics",
        "dst_diagnose",
        "dst_logs",
        "dst_items",
        "dst_server_start",
        "dst_server_stop",
        "dst_console_exec",
        "dst_players_list",
        "dst_player_action",
        "dst_mods_list",
        "dst_mods_search",
        "dst_mod_install",
        "dst_mod_remove",
        "dst_mod_queue",
        "dst_mod_check_updates",
        "dst_saves_list",
        "dst_save_apply",
        "dst_save_config",
        "dst_config",
        "dst_schedules",
        "dst_dev_projects",
        "dst_dev_files",
        "dst_dev_apply",
    ];
    expected.sort();
    assert_eq!(names, expected);
    assert_eq!(tools.len(), 24);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(
            tool["description"].as_str().is_some_and(|text| !text.is_empty()),
            "{name} missing description"
        );
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{name} schema type");
        assert!(schema["properties"].is_object(), "{name} properties");
        assert!(schema["required"].is_array(), "{name} required");
    }
}

#[test]
fn mcp_read_only_tools_and_confirm_gates() {
    let fixture = Fixture::new("readonly");
    let log = fixture
        .lib()
        .join(format!("DSTJIT_{CLUSTER}_Master.log"));
    fs::write(
        &log,
        "line one\nline two needle\nline three\nanother needle line\nline five\n",
    )
    .unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &["--mcp"]);
    let mut mcp = Mcp::connect(serve);

    // 存档列表 + apply 的 confirm 门禁。
    let saves = mcp.tool_ok("dst_saves_list", json!({}));
    assert_eq!(saves["active_cluster"], Value::Null);
    assert!(
        saves["saves"]
            .as_array()
            .unwrap()
            .iter()
            .any(|save| save["cluster"] == CLUSTER)
    );
    let message = mcp.tool_err("dst_save_apply", json!({ "cluster": CLUSTER }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_save_apply",
        json!({ "cluster": CLUSTER, "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert_eq!(
        mcp.tool_ok("dst_saves_list", json!({}))["active_cluster"],
        Value::Null
    );
    let applied = mcp.tool_ok(
        "dst_save_apply",
        json!({ "cluster": CLUSTER, "confirm": true }),
    );
    assert_eq!(applied["active_cluster"], CLUSTER);
    assert_eq!(applied["restart_required"], false);

    // dst_status / dst_metrics / dst_diagnose。
    let status = mcp.tool_ok("dst_status", json!({}));
    assert_eq!(status["running"], false);
    assert!(status["cpu_count"].as_u64().is_some_and(|n| n > 0), "{status}");
    assert!(status["mem_total_kb"].as_u64().is_some_and(|n| n > 0), "{status}");
    assert_eq!(status["connect"]["cluster"], CLUSTER);
    assert!(status["connect"]["address"].is_string(), "{status}");
    assert!(status["connect"]["port"].as_u64().is_some(), "{status}");
    assert_eq!(status["console_shards"].as_array().unwrap().len(), 2);

    let metrics = mcp.tool_ok("dst_metrics", json!({ "window_s": 9999 }));
    assert_eq!(metrics["window_s"], 600);
    assert_eq!(metrics["points"], 0);
    assert!(metrics.get("samples").is_none(), "raw samples leaked");
    let metrics = mcp.tool_ok("dst_metrics", json!({ "window_s": 0 }));
    assert_eq!(metrics["window_s"], 1);
    let metrics = mcp.tool_ok("dst_metrics", json!({}));
    assert_eq!(metrics["window_s"], 60);

    let diagnose = mcp.tool_ok("dst_diagnose", json!({ "refresh": true }));
    assert!(diagnose["doctor"]["summary"]["ok"].is_u64(), "{diagnose}");
    assert!(diagnose["doctor"]["checks"].is_array(), "{diagnose}");
    assert!(diagnose["install"]["installed"].is_boolean(), "{diagnose}");
    assert!(diagnose["install"]["libs"].is_object(), "{diagnose}");

    // dst_logs：lines / search / clamp。
    let logs = mcp.tool_ok("dst_logs", json!({ "shard": "Master", "lines": 2 }));
    assert_eq!(logs["count"], 2);
    assert_eq!(
        logs["lines"],
        json!(["another needle line", "line five"])
    );
    let logs = mcp.tool_ok(
        "dst_logs",
        json!({ "shard": "Master", "lines": 100, "search": "needle" }),
    );
    assert_eq!(logs["count"], 2);
    assert_eq!(
        logs["lines"],
        json!(["line two needle", "another needle line"])
    );
    let logs = mcp.tool_ok("dst_logs", json!({ "shard": "Master", "lines": 9999 }));
    assert_eq!(logs["count"], 5);

    // dst_items：搜索 + limit clamp + 体积受控。
    let items = mcp.tool_ok("dst_items", json!({ "query": "abigail", "limit": 5 }));
    let list = items["items"].as_array().unwrap();
    assert!(!list.is_empty() && list.len() <= 5);
    assert!(list[0]["id"].is_string() && list[0]["name"].is_string());
    assert!(items["total"].as_u64().unwrap() >= list.len() as u64);
    let items = mcp.tool_ok("dst_items", json!({ "limit": 9999 }));
    assert_eq!(items["limit"], 100);
    assert_eq!(items["items"].as_array().unwrap().len(), 100);
    assert!(items["total"].as_u64().unwrap() > 1000);
    let result = mcp.call_tool("dst_items", json!({}));
    assert!(tool_text(&result).len() < 40_000, "items output too large");

    // 模组列表 / 搜索 / 更新检查 / 队列 status。
    let mods = mcp.tool_ok("dst_mods_list", json!({}));
    assert!(
        mods["mods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "12345")
    );
    assert!(mods["setup"].is_array(), "{mods}");
    let search = mcp.tool_ok(
        "dst_mods_search",
        json!({ "query": "12345", "local_only": true }),
    );
    assert_eq!(search["ok"], true);
    assert!(
        search["local"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "12345")
    );
    let updates = mcp.tool_ok("dst_mod_check_updates", json!({ "cluster": CLUSTER }));
    assert!(updates["mods"].is_array(), "{updates}");
    let queue = read_queue_snapshot(&mut mcp);
    assert_eq!(queue["pending"], json!([]));
    assert!(queue["stats"].is_object());
    let message = mcp.tool_err(
        "dst_mod_queue",
        json!({ "op": "enqueue", "action": "download", "ids": ["999999"] }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_mod_queue",
        json!({
            "op": "enqueue",
            "action": "download",
            "ids": ["999999"],
            "confirm": false,
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert_eq!(read_queue_snapshot(&mut mcp)["pending"], json!([]));
    let message = mcp.tool_err("dst_mod_queue", json!({ "op": "cancel", "id": "999999" }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err("dst_mod_queue", json!({ "op": "clear" }));
    assert!(message.contains("confirm=true"), "{message}");
    let enqueued = mcp.tool_ok(
        "dst_mod_queue",
        json!({
            "op": "enqueue",
            "action": "download",
            "ids": ["999999"],
            "confirm": true,
        }),
    );
    assert_eq!(enqueued["queued"], 1);
    let accepted = wait_until(Duration::from_secs(5), || {
        let snapshot = read_queue_snapshot(&mut mcp);
        snapshot["pending"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["id"] == "999999"))
            || snapshot["running"]
                .as_object()
                .is_some_and(|running| running["id"] == "999999")
            || snapshot["recent"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["id"] == "999999"))
    });
    assert!(accepted, "confirmed enqueue never appeared in queue");
    assert_eq!(
        mcp.tool_ok("dst_mod_queue", json!({ "op": "clear", "confirm": true }))["ok"],
        true
    );

    // dst_mod_install / dst_mod_remove confirm 门禁。
    let message = mcp.tool_err("dst_mod_install", json!({ "ids": ["555555"] }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_mod_install",
        json!({ "ids": ["555555"], "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let installed = mcp.tool_ok(
        "dst_mod_install",
        json!({ "ids": ["555555"], "confirm": true }),
    );
    assert!(installed["job"].as_str().is_some(), "{installed}");
    assert_eq!(installed["jobs"].as_array().unwrap().len(), 1);

    let mods_dir = fixture.server().join("mods/12345");
    let message = mcp.tool_err("dst_mod_remove", json!({ "id": "12345" }));
    assert!(message.contains("confirm=true"), "{message}");
    assert!(mods_dir.is_dir());
    let removed = mcp.tool_ok(
        "dst_mod_remove",
        json!({ "id": "12345", "confirm": true }),
    );
    assert_eq!(removed["ok"], true);
    assert!(!mods_dir.exists());

    // dst_config read/write 门禁。
    let config = mcp.tool_ok("dst_config", json!({ "op": "read" }));
    assert_eq!(config["values"]["tick_probe"], true);
    assert!(!config["schema"]["fields"].as_array().unwrap().is_empty());
    let message = mcp.tool_err(
        "dst_config",
        json!({ "op": "write", "values": { "tick_probe": false } }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_config",
        json!({ "op": "write", "values": { "tick_probe": false }, "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert_eq!(
        mcp.tool_ok("dst_config", json!({ "op": "read" }))["values"]["tick_probe"],
        true
    );
    let written = mcp.tool_ok(
        "dst_config",
        json!({ "op": "write", "values": { "tick_probe": false }, "confirm": true }),
    );
    assert_eq!(written["written"], json!(["tick_probe"]));
    assert_eq!(
        mcp.tool_ok("dst_config", json!({ "op": "read" }))["values"]["tick_probe"],
        false
    );

    // dst_save_config read/write 门禁（cluster + shard）。
    let save_config = mcp.tool_ok(
        "dst_save_config",
        json!({ "op": "read", "cluster": CLUSTER }),
    );
    assert_eq!(save_config["values"]["max_players"], 6);
    assert!(!save_config["schema"]["fields"].as_array().unwrap().is_empty());
    let shard_config = mcp.tool_ok(
        "dst_save_config",
        json!({ "op": "read", "cluster": CLUSTER, "shard": "Master" }),
    );
    assert!(shard_config["values"].is_object());
    let message = mcp.tool_err(
        "dst_save_config",
        json!({ "op": "write", "cluster": CLUSTER, "values": { "max_players": 8 } }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let cluster_ini = fixture.saves_root().join(CLUSTER).join("cluster.ini");
    assert!(fs::read_to_string(&cluster_ini).unwrap().contains("max_players = 6"));
    let message = mcp.tool_err(
        "dst_save_config",
        json!({
            "op": "write",
            "cluster": CLUSTER,
            "values": { "max_players": 8 },
            "confirm": false,
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(fs::read_to_string(&cluster_ini).unwrap().contains("max_players = 6"));
    let written = mcp.tool_ok(
        "dst_save_config",
        json!({
            "op": "write",
            "cluster": CLUSTER,
            "values": { "max_players": 8 },
            "confirm": true,
        }),
    );
    assert_eq!(written["written"], json!(["max_players"]));
    assert!(fs::read_to_string(&cluster_ini).unwrap().contains("max_players = 8"));
    assert_eq!(
        mcp.tool_ok(
            "dst_save_config",
            json!({ "op": "read", "cluster": CLUSTER }),
        )["values"]["max_players"],
        8
    );

    // dst_schedules list/create/run/delete 门禁。
    assert_eq!(
        mcp.tool_ok("dst_schedules", json!({ "op": "list" }))["schedules"],
        json!([])
    );
    let schedule_body = json!({
        "name": "mcp task",
        "cron": "0 0 * * *",
        "script": "print('hi')",
        "target": { "shard": "master" },
        "enabled": true,
    });
    let message = mcp.tool_err(
        "dst_schedules",
        json!({ "op": "create", "schedule": schedule_body }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert_eq!(
        mcp.tool_ok("dst_schedules", json!({ "op": "list" }))["schedules"],
        json!([])
    );
    let created = mcp.tool_ok(
        "dst_schedules",
        json!({ "op": "create", "schedule": schedule_body, "confirm": true }),
    );
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(
        mcp.tool_ok("dst_schedules", json!({ "op": "list" }))["schedules"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let message = mcp.tool_err("dst_schedules", json!({ "op": "run", "id": id }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err("dst_schedules", json!({ "op": "delete", "id": id }));
    assert!(message.contains("confirm=true"), "{message}");
    let run = mcp.tool_ok(
        "dst_schedules",
        json!({ "op": "run", "id": id, "confirm": true }),
    );
    assert_eq!(run["status"], "skipped");
    let deleted = mcp.tool_ok(
        "dst_schedules",
        json!({ "op": "delete", "id": id, "confirm": true }),
    );
    assert_eq!(deleted["ok"], true);
    assert_eq!(
        mcp.tool_ok("dst_schedules", json!({ "op": "list" }))["schedules"],
        json!([])
    );

    // dst_dev_projects list/create/update 门禁。
    assert_eq!(
        mcp.tool_ok("dst_dev_projects", json!({ "op": "list" }))["projects"],
        json!([])
    );
    let dev_mods = fixture.server().join("dev_mods/mcp_demo");
    let message = mcp.tool_err(
        "dst_dev_projects",
        json!({ "op": "create", "name": "mcp_demo", "template": "blank" }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!dev_mods.exists());
    let message = mcp.tool_err(
        "dst_dev_projects",
        json!({
            "op": "create",
            "name": "mcp_demo",
            "template": "blank",
            "confirm": false,
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!dev_mods.exists());
    let created = mcp.tool_ok(
        "dst_dev_projects",
        json!({
            "op": "create",
            "name": "mcp_demo",
            "template": "blank",
            "description": "mcp project",
            "confirm": true,
        }),
    );
    assert_eq!(created["folder"], "mcp_demo");
    assert!(dev_mods.join("modinfo.lua").is_file());
    assert!(
        mcp.tool_ok("dst_dev_projects", json!({ "op": "list" }))["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|project| project["folder"] == "mcp_demo")
    );
    let message = mcp.tool_err(
        "dst_dev_projects",
        json!({ "op": "update", "folder": "mcp_demo", "description": "changed" }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let updated = mcp.tool_ok(
        "dst_dev_projects",
        json!({
            "op": "update",
            "folder": "mcp_demo",
            "description": "changed",
            "author": "mcp",
            "confirm": true,
        }),
    );
    assert_eq!(updated["folder"], "mcp_demo");
    assert!(
        fs::read_to_string(dev_mods.join("modinfo.lua"))
            .unwrap()
            .contains("changed")
    );

    // dst_dev_files list/read/write/add_template/mkdir 门禁。
    let files = mcp.tool_ok("dst_dev_files", json!({ "op": "list", "folder": "mcp_demo" }));
    assert!(files["files"].is_array());
    let read = mcp.tool_ok(
        "dst_dev_files",
        json!({ "op": "read", "folder": "mcp_demo", "path": "modinfo.lua" }),
    );
    assert!(
        read["content"]
            .as_str()
            .is_some_and(|text| text.contains("changed"))
    );
    let demo_file = dev_mods.join("scripts/demo.lua");
    let message = mcp.tool_err(
        "dst_dev_files",
        json!({
            "op": "write",
            "folder": "mcp_demo",
            "path": "scripts/demo.lua",
            "content": "return 1\n",
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!demo_file.exists());
    let message = mcp.tool_err(
        "dst_dev_files",
        json!({
            "op": "write",
            "folder": "mcp_demo",
            "path": "scripts/demo.lua",
            "content": "return 1\n",
            "confirm": false,
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!demo_file.exists());
    let written = mcp.tool_ok(
        "dst_dev_files",
        json!({
            "op": "write",
            "folder": "mcp_demo",
            "path": "scripts/demo.lua",
            "content": "return 1\n",
            "confirm": true,
        }),
    );
    assert_eq!(written["ok"], true);
    assert_eq!(fs::read_to_string(&demo_file).unwrap(), "return 1\n");

    let component = dev_mods.join("scripts/components/thing.lua");
    let message = mcp.tool_err(
        "dst_dev_files",
        json!({
            "op": "add_template",
            "folder": "mcp_demo",
            "template": "component",
            "name": "thing",
        }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!component.exists());
    let added = mcp.tool_ok(
        "dst_dev_files",
        json!({
            "op": "add_template",
            "folder": "mcp_demo",
            "template": "component",
            "name": "thing",
            "confirm": true,
        }),
    );
    assert_eq!(added["ok"], true);
    assert!(component.is_file());

    let maps_dir = dev_mods.join("maps");
    let message = mcp.tool_err(
        "dst_dev_files",
        json!({ "op": "mkdir", "folder": "mcp_demo", "path": "maps" }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!maps_dir.exists());
    let made = mcp.tool_ok(
        "dst_dev_files",
        json!({
            "op": "mkdir",
            "folder": "mcp_demo",
            "path": "maps",
            "confirm": true,
        }),
    );
    assert_eq!(made["path"], "maps");
    assert!(maps_dir.is_dir());

    // dst_dev_apply confirm 门禁 + 真落盘。
    let applied_mod = fixture.server().join("mods/mcp_demo/modinfo.lua");
    let message = mcp.tool_err(
        "dst_dev_apply",
        json!({ "folder": "mcp_demo", "cluster": CLUSTER }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert!(!applied_mod.exists());
    let applied = mcp.tool_ok(
        "dst_dev_apply",
        json!({
            "folder": "mcp_demo",
            "cluster": CLUSTER,
            "confirm": true,
        }),
    );
    assert_eq!(applied["ok"], true);
    assert!(applied_mod.is_file());

    // dst_player_action confirm 门禁（无运行实例，不会触碰任何状态）。
    let message = mcp.tool_err(
        "dst_player_action",
        json!({ "action": "give", "player": "KU_x", "item": "twigs" }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_player_action",
        json!({ "action": "kick", "player": "KU_x", "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
}

#[test]
fn mcp_server_lifecycle_console_exec_and_metrics_sample() {
    let fixture = Fixture::new("server");
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &["--mcp"]);
    let mut mcp = Mcp::connect(serve);

    mcp.tool_ok(
        "dst_save_apply",
        json!({ "cluster": CLUSTER, "confirm": true }),
    );

    // 启动不需要 confirm。
    let started = mcp.tool_ok(
        "dst_server_start",
        json!({ "shards": ["Master"], "vm": "puc" }),
    );
    assert_eq!(started["running"], true);
    assert_eq!(started["cluster"], CLUSTER);
    assert_eq!(started["vm"], "puc");
    assert_eq!(started["shards"], json!(["Master"]));
    assert!(
        started["pids"]["Master"]
            .as_u64()
            .is_some_and(|pid| pid > 0),
        "{started}"
    );

    // 等 FIFO 就绪。
    let ready = wait_until(Duration::from_secs(5), || {
        let status = mcp.tool_ok("dst_status", json!({}));
        status["console_shards"]
            .as_array()
            .is_some_and(|shards| shards.iter().any(|shard| shard["channel_ready"] == true))
    });
    assert!(ready, "console FIFO never became ready");

    // dst_console_exec：不带/confirm=false 拒绝且不写 FIFO；confirm=true 落盘到 stdin。
    let stdin_path = fixture.lib().join("stdin.txt");
    let message = mcp.tool_err("dst_console_exec", json!({ "command": "c_save()" }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_console_exec",
        json!({ "command": "c_save()", "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    thread::sleep(Duration::from_millis(150));
    assert!(!stdin_path.exists(), "rejected console exec wrote to FIFO");

    let sent = mcp.tool_ok(
        "dst_console_exec",
        json!({ "command": "c_save()", "confirm": true }),
    );
    assert_eq!(sent["sent"][0]["shard"], "Master");
    assert_eq!(sent["sent"][0]["ok"], true);
    let seen = wait_until(Duration::from_secs(5), || {
        fs::read_to_string(&stdin_path)
            .map(|text| text.contains("c_save()"))
            .unwrap_or(false)
    });
    assert!(seen, "console exec did not reach server stdin");

    // 等 2 个采样间隔，验证真实指标样本且窗口/体积受控。
    thread::sleep(Duration::from_millis(2300));
    let metrics_result = mcp.call_tool("dst_metrics", json!({ "window_s": 60 }));
    let metrics_text = tool_text(&metrics_result);
    assert!(metrics_text.len() < 4000, "metrics output too large: {metrics_text}");
    let metrics = mcp.tool_ok("dst_metrics", json!({ "window_s": 60 }));
    assert_eq!(metrics["window_s"], 60);
    assert!(metrics["points"].as_u64().unwrap() >= 1, "{metrics}");
    assert!(metrics["latest"]["t"].is_u64(), "{metrics}");
    assert!(metrics.get("samples").is_none(), "raw samples leaked");
    assert!(
        metrics["shards"]
            .as_array()
            .unwrap()
            .iter()
            .any(|shard| shard["name"] == "Master"),
        "{metrics}"
    );

    // dst_server_stop：必须 confirm；拒绝时仍在运行，确认后干净退出。
    let message = mcp.tool_err("dst_server_stop", json!({ "timeout_s": 2 }));
    assert!(message.contains("confirm=true"), "{message}");
    let message = mcp.tool_err(
        "dst_server_stop",
        json!({ "timeout_s": 2, "confirm": false }),
    );
    assert!(message.contains("confirm=true"), "{message}");
    assert_eq!(mcp.tool_ok("dst_status", json!({}))["running"], true);

    let stopped = mcp.tool_ok(
        "dst_server_stop",
        json!({ "graceful": true, "timeout_s": 2, "confirm": true }),
    );
    assert_eq!(stopped["ok"], true);
    assert_eq!(stopped["shards"], json!(["Master"]));
    let stopped_ok = wait_until(Duration::from_secs(5), || {
        mcp.tool_ok("dst_status", json!({}))["running"] == false
    });
    assert!(stopped_ok, "server still marked running after stop");

    let players = mcp.tool_ok("dst_players_list", json!({}));
    assert_eq!(players["players"], json!([]));
    assert_eq!(players["shards"], json!([]));
}

#[test]
fn mcp_is_disabled_by_default_and_returns_404() {
    let help = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .args(["serve", "--help"])
        .output()
        .expect("run serve --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("--mcp"), "{help_text}");

    let fixture = Fixture::new_bare("disabled");
    let serve = Serve::spawn_no_saves(&fixture.server(), &[], &[]);

    let (status, _, body) = serve.request("GET", "/api/health", &[], "");
    assert_eq!(status, 200, "{body}");

    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "disabled-test", "version": "0.1" },
        },
    })
    .to_string();
    let (status, headers, body) = serve.request(
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        &initialize,
    );
    assert_eq!(status, 404, "{body}");
    assert!(
        !body.to_ascii_lowercase().contains("<html")
            && !body.contains("<!doctype"),
        "disabled /mcp fell through to SPA index: {body}"
    );
    assert!(
        body.contains("MCP") || body.contains("mcp") || body.contains("error"),
        "disabled /mcp body should explain: {body}"
    );
    assert!(
        headers
            .get("content-type")
            .is_some_and(|value| value.starts_with("application/json")),
        "{headers:?}"
    );

    let (status, _, body) = serve.request("GET", "/mcp", &[], "");
    assert_eq!(status, 404, "{body}");
    assert!(!body.to_ascii_lowercase().contains("<html"));
    let (status, _, body) = serve.request("DELETE", "/mcp", &[], "");
    assert_eq!(status, 404, "{body}");
    assert!(!body.to_ascii_lowercase().contains("<html"));
}
