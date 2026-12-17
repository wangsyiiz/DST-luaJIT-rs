//! 17a：`dstjit serve` 后端 API 端到端用例（假可执行文件，不依赖真专服）。

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const ENTRY: &str = "dontstarve_dedicated_server_nullrenderer_x64";
const CLUSTER: &str = "Cluster_Console";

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
        fixture.add_cluster(
            CLUSTER,
            "[SHARD]\nshard_enabled = true\n",
            &[
                ("Master", true, "[SHARD]\nis_master = true\n"),
                ("Caves", false, "[SHARD]\nis_master = false\n"),
            ],
        );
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
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dstjit-console-{label}-{}-{stamp}",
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

    fn build_skeleton(&self) {
        let server = self.server();
        let bin64 = server.join("bin64");
        fs::create_dir_all(&bin64).unwrap();
        let entry = bin64.join(ENTRY);
        fs::write(
            &entry,
            "#!/bin/sh\n\
             echo \"$@\" >> \"$(dirname \"$DSTJIT_CONFIG\")/argv.txt\"\n\
             pwd >> \"$(dirname \"$DSTJIT_CONFIG\")/cwd.txt\"\n\
             echo \"fake-start shard=$2\"\n\
             i=0\n\
             while :; do i=$((i+1)); done\n",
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
    }

    fn add_cluster(&self, name: &str, cluster_ini: &str, shards: &[(&str, bool, &str)]) {
        let cluster = self.saves_root().join(name);
        fs::create_dir_all(&cluster).unwrap();
        fs::write(cluster.join("cluster.ini"), cluster_ini).unwrap();
        for (shard, master, server_ini) in shards {
            let dir = cluster.join(shard);
            fs::create_dir_all(&dir).unwrap();
            let text = if server_ini.is_empty() {
                format!(
                    "[SHARD]\nis_master = {}\n",
                    if *master { "true" } else { "false" }
                )
            } else {
                (*server_ini).to_string()
            };
            fs::write(dir.join("server.ini"), text).unwrap();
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

/// 串行化「选空闲端口 → spawn serve → 绑定完成」，避免并行测试抢到同一端口。
static SERVE_SPAWN_LOCK: Mutex<()> = Mutex::new(());

impl Serve {
    fn spawn(server: &Path, saves_root: &Path, extra: &[&str]) -> Self {
        Self::spawn_env(server, saves_root, extra, &[])
    }

    fn spawn_env(server: &Path, saves_root: &Path, extra: &[&str], envs: &[(&str, &str)]) -> Self {
        Self::spawn_impl(
            Path::new(env!("CARGO_BIN_EXE_dstjit")),
            server,
            Some(saves_root),
            extra,
            envs,
        )
    }

    fn spawn_no_saves(server: &Path, extra: &[&str], envs: &[(&str, &str)]) -> Self {
        Self::spawn_impl(
            Path::new(env!("CARGO_BIN_EXE_dstjit")),
            server,
            None,
            extra,
            envs,
        )
    }

    fn spawn_bin(
        bin: &Path,
        server: &Path,
        saves_root: &Path,
        extra: &[&str],
        envs: &[(&str, &str)],
    ) -> Self {
        Self::spawn_impl(bin, server, Some(saves_root), extra, envs)
    }

    fn spawn_impl(
        bin: &Path,
        server: &Path,
        saves_root: Option<&Path>,
        extra: &[&str],
        envs: &[(&str, &str)],
    ) -> Self {
        let _spawn_guard = SERVE_SPAWN_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let addr = SocketAddr::from(([127, 0, 0, 1], free_port()));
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

    fn http(&self, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
        http(self.addr, method, path, body)
    }

    fn headers(&self, method: &str, path: &str) -> (u16, HashMap<String, String>) {
        http_headers(self.addr, method, path)
    }

    fn bytes(&self, path: &str) -> (u16, HashMap<String, String>, Vec<u8>) {
        http_bytes(self.addr, path)
    }

    fn upload(&self, path: &str, filename: &str, bytes: &[u8]) -> (u16, String) {
        http_multipart(self.addr, path, filename, bytes)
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

fn http_multipart(addr: SocketAddr, path: &str, filename: &str, bytes: &[u8]) -> (u16, String) {
    const BOUNDARY: &str = "----dstjit-test-boundary";
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/zip\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());

    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: multipart/form-data; boundary={BOUNDARY}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    stream.write_all(&body).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    parse_response(&response)
}

fn http_headers(addr: SocketAddr, method: &str, path: &str) -> (u16, HashMap<String, String>) {
    let (status, headers, _) = http_bytes_with_method(addr, method, path);
    (status, headers)
}

fn http_bytes(addr: SocketAddr, path: &str) -> (u16, HashMap<String, String>, Vec<u8>) {
    http_bytes_with_method(addr, "GET", path)
}

fn http_bytes_with_method(
    addr: SocketAddr,
    method: &str,
    path: &str,
) -> (u16, HashMap<String, String>, Vec<u8>) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    parse_response_bytes(&response)
}

fn parse_response(bytes: &[u8]) -> (u16, String) {
    let (status, _, body) = parse_response_bytes(bytes);
    (status, String::from_utf8_lossy(&body).into_owned())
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

fn wait_for_text_containing(path: &Path, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path)
            && text.contains(needle)
        {
            return text;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("{} does not contain {needle}", path.display());
}

fn arg_value<'a>(line: &'a str, flag: &str) -> Option<&'a str> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    parts
        .iter()
        .position(|part| *part == flag)
        .and_then(|index| parts.get(index + 1).copied())
}

fn mkfifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed: {}", path.display());
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn install_entry_script(server: &Path, script: &str) {
    let entry = server.join("bin64").join(ENTRY);
    fs::write(&entry, script).unwrap();
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();
}

fn read_fifo_once(path: PathBuf) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .open(&path)
            .expect("open fifo");
        let mut data = Vec::new();
        let mut chunk = [0u8; 256];
        loop {
            let count = file.read(&mut chunk).expect("read fifo");
            if count == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..count]);
            if data.contains(&b'\n') {
                break;
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    })
}

fn tick_log_path(fixture: &Fixture) -> PathBuf {
    fixture
        .server()
        .join("bin64/lib64/dstjit")
        .join(format!("DSTJIT_{CLUSTER}_Master.log"))
}

fn append_log(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
    file.flush().unwrap();
}

fn write_queue_config(server: &Path, mods_queue: &str) {
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(
        lib.join("dstjit.json"),
        format!("{{\"mods_queue\":{{{mods_queue}}}}}"),
    )
    .unwrap();
}

fn queue_fake_dstjit(root: &Path) -> PathBuf {
    let path = root.join("queue-fake-dstjit");
    let body = r#"dir=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "--dir" ]; then dir="$arg"; fi
  prev="$arg"
done
sub="$1 $2"
id="$3"
if [ "$1" = "mod" ] && [ "$2" = "list" ]; then
  printf '{"mods":[{"id":"101","name":"One","installed":true,"size_kb":1,"enabled":{},"configuration_options":{}},{"id":"102","name":"Two","installed":true,"size_kb":1,"enabled":{},"configuration_options":{}}],"setup":[]}\n'
  exit 0
fi
echo "$2 $id" >> "$QUEUE_LOG"
case "$id" in
  701)
    printf '{"event":"start","id":"701"}\n'
    printf '{"event":"progress","id":"701","percent":12.3,"bytes":1234567,"total":9876543}\n'
    sleep 1
    printf '{"event":"progress","id":"701","percent":90.0,"bytes":9000000,"total":9876543}\n'
    mkdir -p "$dir/mods/701"
    printf 'name = "Queued Mod"\n' > "$dir/mods/701/modinfo.lua"
    printf '{"event":"staged"}\n'
    printf '{"event":"done","id":"701","files":1,"size_kb":1}\n'
    exit 0
    ;;
  702)
    printf '{"event":"start","id":"702"}\n'
    printf '{"event":"error","id":"702","error":"bad download"}\n'
    exit 1
    ;;
  703)
    printf '{"event":"start","id":"703"}\n'
    sleep 30
    exit 0
    ;;
  704)
    printf '{"event":"start","id":"704"}\n'
    printf '{"event":"progress","id":"704","percent":5.0,"bytes":5,"total":100}\n'
    sleep 30
    exit 0
    ;;
  705)
    printf '{"event":"start","id":"705"}\n'
    i=0
    while [ $i -lt 50 ]; do
      i=$((i+1))
      printf '{"event":"progress","id":"705","percent":%s,"bytes":%s,"total":100}\n' "$i" "$i"
      sleep 0.2
    done
    exit 0
    ;;
  *)
    printf '{"event":"start","id":"%s"}\n' "$id"
    printf '{"event":"done","id":"%s","files":1,"size_kb":1}\n' "$id"
    exit 0
    ;;
esac
"#;
    write_executable(&path, body);
    path
}

fn start_master(serve: &Serve) {
    let (status, body) = serve.http("POST", &format!("/api/saves/{CLUSTER}/apply"), Some("{}"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"puc","shard":"Master","skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let started = json_body(&body);
    assert!(
        started["pids"]["Master"]
            .as_u64()
            .is_some_and(|pid| pid > 0)
    );
}

fn stop_master(serve: &Serve) {
    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":false,"timeout_s":3}"#),
    );
    assert!(status == 200 || status == 409, "{body}");
}

fn expected_tick(n: u64, avg: f64, p50: f64, p95: f64, p99: f64, max: f64) -> String {
    format!(
        "DSTJIT_TICK shard=Master n={n} avg={avg:.3} p50={p50:.3} p95={p95:.3} p99={p99:.3} max={max:.3}\n"
    )
}

fn assert_sample(sample: &Value, n: u64, avg: f64, p50: f64, p95: f64, p99: f64, max: f64) {
    for (key, want) in [
        ("n", n as f64),
        ("avg", avg),
        ("p50", p50),
        ("p95", p95),
        ("p99", p99),
        ("max", max),
    ] {
        let got = if key == "n" {
            sample[key].as_u64().map(|value| value as f64)
        } else {
            sample[key].as_f64()
        }
        .unwrap_or_else(|| panic!("{key} missing in {sample}"));
        assert!((got - want).abs() < 1e-9, "{key}: got {got}, want {want}");
    }
}

#[test]
fn tick_api_reads_shard_log_ring_and_state() {
    let fixture = Fixture::new("tick-on");
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    let serve = Serve::spawn(
        &server,
        &saves_root,
        &["--tick-probe", "--tick-history", "2"],
    );

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_probe"], true);
    // 还没启动：配置开启但本次运行尚未采集。
    assert_eq!(json_body(&body)["tick_active"], false);

    start_master(&serve);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_active"], true);
    let log = tick_log_path(&fixture);
    append_log(&log, &expected_tick(1, 1.1, 1.2, 1.3, 1.4, 9.9));
    append_log(&log, &expected_tick(2, 2.1, 2.2, 2.3, 2.4, 8.8));
    append_log(&log, &expected_tick(3, 3.1, 3.2, 3.3, 3.4, 7.7));
    append_log(
        &log,
        "DSTJIT_TICK_TOTAL shard=Master n=999 avg=4.1 p50=4.2 p95=4.3 p99=4.4 max=6.6\n",
    );

    let tick = wait_for_json(
        &serve,
        "/api/tick?shard=Master",
        Duration::from_secs(5),
        |value| {
            value["enabled"] == true
                && value["shards"][0]["series"]
                    .as_array()
                    .is_some_and(|series| series.len() == 2)
                && value["shards"][0]["total"]["n"] == 999
        },
    );
    let shard = &tick["shards"][0];
    assert_eq!(shard["shard"], "Master");
    assert_sample(&shard["window"], 3, 3.1, 3.2, 3.3, 3.4, 7.7);
    let series = shard["series"].as_array().unwrap();
    assert_eq!(series.len(), 2);
    assert_sample(&series[0], 2, 2.1, 2.2, 2.3, 2.4, 8.8);
    assert_sample(&series[1], 3, 3.1, 3.2, 3.3, 3.4, 7.7);
    assert_sample(&shard["total"], 999, 4.1, 4.2, 4.3, 4.4, 6.6);

    let (status, body) = serve.http("GET", "/api/tick?shard=Missing", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body), json!({ "enabled": true, "shards": [] }));

    stop_master(&serve);
    let state = wait_for_json(&serve, "/api/state", Duration::from_secs(5), |value| {
        value["running"] == false
    });
    assert_eq!(state["tick_active"], false);
    assert_eq!(state["tick_probe"], true);
}

#[test]
fn tick_api_disabled_shape_and_state() {
    let fixture = Fixture::new("tick-off");
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    // 默认开启；显式 `--tick-probe=false` 关闭。
    let serve = Serve::spawn(&server, &saves_root, &["--tick-probe=false"]);

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_probe"], false);
    assert_eq!(json_body(&body)["tick_active"], false);

    start_master(&serve);
    let log = tick_log_path(&fixture);
    append_log(&log, &expected_tick(600, 0.3, 0.2, 0.6, 1.0, 5.0));
    thread::sleep(Duration::from_millis(400));

    let (status, body) = serve.http("GET", "/api/tick", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body), json!({ "enabled": false, "shards": [] }));
    stop_master(&serve);
}

#[test]
fn tick_probe_config_enables_state() {
    let fixture = Fixture::new("tick-config");
    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("dstjit.json"), r#"{"tick_probe":true}"#).unwrap();

    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_probe"], true);
}

#[test]
fn tick_probe_put_updates_state_without_restart() {
    let fixture = Fixture::new("tick-put");
    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("dstjit.json"), r#"{"tick_probe":false}"#).unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_probe"], false);
    assert_eq!(json_body(&body)["tick_active"], false);

    // PUT 写 tick_probe：无需重启 serve，内存有效值立即变化。
    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"tick_probe":true}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_probe"], true);
    assert_eq!(json_body(&body)["tick_active"], false);

    // 下一次 start 按新值注入：启动后本次运行真的在采集。
    start_master(&serve);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["tick_active"], true);
    let (status, body) = serve.http("GET", "/api/tick", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["enabled"], true);

    stop_master(&serve);
    let state = wait_for_json(&serve, "/api/state", Duration::from_secs(5), |value| {
        value["running"] == false
    });
    assert_eq!(state["tick_active"], false);
    assert_eq!(state["tick_probe"], true);
    let (status, body) = serve.http("GET", "/api/tick", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["enabled"], false);
}

#[test]
fn metrics_follow_instance_lifecycle() {
    let fixture = Fixture::new("metrics-follow");
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    // 没有实例：不采样，缓冲为空。
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["metrics_active"], false);
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["samples"], json!([]));

    // start 后即使没有任何 /api/metrics 请求也持续采样。
    start_master(&serve);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    let started_state = json_body(&body);
    assert_eq!(started_state["metrics_active"], true);
    let first_run_id = started_state["run_id"].as_u64().unwrap();
    assert!(first_run_id >= 1, "{started_state}");
    assert_eq!(
        json_body(&serve.http("GET", "/api/metrics?window=600", None).1)["samples"],
        json!([])
    );
    wait_for_json(
        &serve,
        "/api/metrics?window=600",
        Duration::from_secs(8),
        |value| {
            value["samples"]
                .as_array()
                .is_some_and(|samples| samples.len() >= 2)
        },
    );
    let before_stop = wait_for_json(
        &serve,
        "/api/metrics?window=600",
        Duration::from_secs(8),
        |value| {
            value["samples"]
                .as_array()
                .and_then(|samples| samples.last())
                .is_some_and(|sample| {
                    sample["shards"]
                        .as_array()
                        .is_some_and(|shards| !shards.is_empty())
                })
        },
    );
    let count_before_stop = before_stop["samples"].as_array().unwrap().len();
    assert!(count_before_stop >= 2, "{before_stop}");

    // stop：只停采样，样本保留（图表冻结）。
    stop_master(&serve);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["running"], false);
    assert_eq!(json_body(&body)["metrics_active"], false);
    assert_eq!(json_body(&body)["run_id"].as_u64(), Some(first_run_id));
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    let frozen = json_body(&body);
    let frozen_count = frozen["samples"].as_array().unwrap().len();
    assert!(
        frozen_count >= count_before_stop,
        "stop 不应清空：before={count_before_stop} after={frozen_count}"
    );
    thread::sleep(Duration::from_millis(1500));
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        json_body(&body)["samples"].as_array().unwrap().len(),
        frozen_count,
        "stop 后不应继续采样"
    );

    // 再次 start：启动时清空上一轮，第一条样本之前为空，然后从 0 重新累积。
    start_master(&serve);
    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    assert_ne!(
        json_body(&body)["run_id"].as_u64(),
        Some(first_run_id),
        "新一轮运行应有新的 run_id"
    );
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        json_body(&body)["samples"],
        json!([]),
        "再次 start 应先清空上一轮"
    );
    wait_for_json(
        &serve,
        "/api/metrics?window=600",
        Duration::from_secs(8),
        |value| {
            value["samples"]
                .as_array()
                .and_then(|samples| samples.last())
                .is_some_and(|sample| {
                    sample["shards"]
                        .as_array()
                        .is_some_and(|shards| !shards.is_empty())
                })
        },
    );
    stop_master(&serve);
}

#[test]
fn console_backend_lifecycle_metrics_mods_plugins() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let fixture = Fixture::new("api");
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    let steamcmd = fixture.root.join("fake-steamcmd");
    write_executable(
        &steamcmd,
        "dir=\"\"\n\
         id=\"\"\n\
         while [ $# -gt 0 ]; do\n\
           case \"$1\" in\n\
             +force_install_dir) dir=\"$2\"; shift 2 ;;\n\
             +workshop_download_item) id=\"$3\"; shift 3 ;;\n\
             *) shift ;;\n\
           esac\n\
         done\n\
         mkdir -p \"$dir/steamapps/workshop/content/322330/$id\"\n\
         printf 'name = \"CLI Mod\"\\n' > \"$dir/steamapps/workshop/content/322330/$id/modinfo.lua\"",
    );
    let serve = Serve::spawn_env(
        &server,
        &saves_root,
        &["--history", "600"],
        &[("DSTJIT_STEAMCMD", steamcmd.to_str().unwrap())],
    );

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
    assert_eq!(state["metrics_active"], false);
    assert!(
        state["dir"]
            .as_str()
            .is_some_and(|dir| dir.ends_with("server"))
    );

    // 采样器跟随实例：还没 start 时不采样、缓冲为空。
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    let idle_metrics = json_body(&body);
    assert_eq!(idle_metrics["samples"], json!([]));
    assert_eq!(idle_metrics["interval_s"], 1);

    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
    );
    assert_eq!(status, 409, "start before apply must conflict: {body}");
    assert!(body.contains("select a save first"), "{body}");

    let (status, body) = serve.http("POST", &format!("/api/saves/{CLUSTER}/apply"), Some("{}"));
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["active_cluster"], CLUSTER);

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
    assert!(started["pids"]["Caves"].as_u64().is_some_and(|pid| pid > 0));

    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
    );
    assert_eq!(
        status, 400,
        "second start must not add running shards: {body}"
    );
    assert!(body.contains("已在运行"), "{body}");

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
            if samples.len() < 3 {
                return false;
            }
            samples.last().is_some_and(|sample| {
                sample["shards"].as_array().is_some_and(|shards| {
                    shards.len() == 2
                        && shards.iter().all(|shard| {
                            shard["cpu_pct"].as_f64().is_some_and(|cpu| cpu > 0.0)
                                && shard["rss_kb"].as_u64().is_some_and(|kb| kb > 0)
                                && shard["cores"]
                                    .as_array()
                                    .is_some_and(|cores| !cores.is_empty())
                        })
                })
            })
        },
    );
    assert_eq!(metrics["interval_s"], 1);
    let samples = metrics["samples"].as_array().unwrap();
    assert!(samples.len() >= 3, "{samples:?}");
    let last = samples.last().unwrap();
    let shards = last["shards"].as_array().unwrap();
    assert_eq!(shards.len(), 2, "{last}");
    let names: Vec<&str> = shards.iter().filter_map(|s| s["name"].as_str()).collect();
    assert_eq!(names, ["Caves", "Master"], "{last}");
    for shard in shards {
        let cores = shard["cores"].as_array().unwrap();
        assert!(!cores.is_empty(), "{shard}");
        let core_sum: f64 = cores
            .iter()
            .map(|core| core["cpu_pct"].as_f64().unwrap())
            .sum();
        assert!(
            (shard["cpu_pct"].as_f64().unwrap() - core_sum).abs() < 0.01,
            "{shard}"
        );
        let mut ids: Vec<u64> = cores
            .iter()
            .map(|core| core["core"].as_u64().unwrap())
            .collect();
        let sorted = ids.clone();
        ids.sort();
        assert_eq!(ids, sorted, "{shard}");
    }
    let cpu_sum: f64 = shards.iter().map(|s| s["cpu_pct"].as_f64().unwrap()).sum();
    let rss_sum: u64 = shards.iter().map(|s| s["rss_kb"].as_u64().unwrap()).sum();
    assert!(
        (last["cpu_pct"].as_f64().unwrap() - cpu_sum).abs() < 0.01,
        "{last}"
    );
    assert_eq!(last["rss_kb"].as_u64().unwrap(), rss_sum);
    assert!(last.get("mem_total_kb").is_none(), "{last}");
    assert!(last.get("cpu_count").is_none(), "{last}");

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

    // stop 只冻结采样，停机前的曲线仍可读。
    let (status, body) = serve.http("GET", "/api/metrics?window=600", None);
    assert_eq!(status, 200, "{body}");
    let after_stop = json_body(&body);
    let last = after_stop["samples"].as_array().unwrap().last().unwrap();
    assert!(
        last["shards"]
            .as_array()
            .is_some_and(|shards| !shards.is_empty()),
        "stop 后应保留停机前样本: {last}"
    );

    let (status, body) = serve.http("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    let state = json_body(&body);
    assert_eq!(state["running"], false);
    assert_eq!(state["pids"], json!({}));
    assert_eq!(state["metrics_active"], false);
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
    assert_eq!(status, 202, "{body}");
    let job_id = json_body(&body)["job"]
        .as_str()
        .expect("job id in response")
        .to_string();
    let job = wait_for_json(
        &serve,
        &format!("/api/mods/jobs/{job_id}"),
        Duration::from_secs(20),
        |value| value["state"] == "succeeded" || value["state"] == "failed",
    );
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["id"], "999");
    assert_eq!(job["error"], Value::Null);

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
    let overrides =
        fs::read_to_string(saves_root.join(CLUSTER).join("Master/modoverrides.lua")).unwrap();
    assert!(!overrides.contains("[\"999\"]"), "{overrides}");

    let (status, body) = serve.http("GET", "/api/plugins", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["plugins"], json!([]));
    let (status, _) = serve.http("GET", "/api/plugins/unknown", None);
    assert_eq!(status, 404);
}

#[test]
fn mod_download_job_success_and_duplicate_submit() {
    let fixture = Fixture::new("modjob-ok");
    let fake = fixture.root.join("fake-dstjit");
    write_executable(
        &fake,
        "if [ \"$1\" = \"mod\" ] && [ \"$2\" = \"list\" ]; then\n\
           printf '{\"mods\":[{\"id\":\"777\",\"name\":\"Fake Mod\",\"installed\":true,\"size_kb\":0,\"enabled\":{},\"configuration_options\":{}}],\"setup\":[]}\\n'\n\
           exit 0\n\
         fi\n\
         if [ \"$1\" = \"mod\" ] && [ \"$2\" = \"info\" ]; then\n\
           printf '{\"id\":\"%s\",\"ok\":true,\"name\":\"Fake Mod\",\"configuration_options\":[],\"locale\":\"en\"}\\n' \"$3\"\n\
           exit 0\n\
         fi\n\
         dir=\"\"\n\
         id=\"\"\n\
         while [ $# -gt 0 ]; do\n\
           case \"$1\" in\n\
             --dir) dir=\"$2\"; shift 2 ;;\n\
             --cluster|--shard|--steamcmd) shift 2 ;;\n\
             --enable|--json|mod|add) shift ;;\n\
             *) id=\"$1\"; shift ;;\n\
           esac\n\
         done\n\
         sleep 1\n\
         mkdir -p \"$dir/mods/$id\"\n\
         printf 'name = \"Fake Mod\"\\n' > \"$dir/mods/$id/modinfo.lua\"\n\
         printf '{\"modid\":\"%s\",\"name\":\"Fake Mod\",\"size\":0,\"dir\":\"%s/mods/%s\",\"setup\":\"\",\"installed\":true,\"download\":\"steamcmd\",\"enabled\":[]}\\n' \"$id\" \"$dir\" \"$id\"",
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[("DSTJIT_BIN", fake.to_str().unwrap())],
    );

    let (status, body) = serve.http("POST", "/api/mods/add", Some(r#"{"id":"workshop-777"}"#));
    assert_eq!(status, 202, "{body}");
    let first = json_body(&body)["job"]
        .as_str()
        .expect("job id")
        .to_string();
    let (status, body) = serve.http("POST", "/api/mods/add", Some(r#"{"id":"777"}"#));
    assert_eq!(status, 202, "{body}");
    let second = json_body(&body)["job"]
        .as_str()
        .expect("job id")
        .to_string();
    assert_eq!(first, second, "duplicate submit must reuse the active job");

    let job = wait_for_json(
        &serve,
        &format!("/api/mods/jobs/{first}"),
        Duration::from_secs(20),
        |value| value["state"] == "succeeded" || value["state"] == "failed",
    );
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["job"], first);
    assert_eq!(job["id"], "777");
    assert_eq!(job["error"], Value::Null);
    assert!(job["started_at"].as_u64().is_some());
    assert!(job["ended_at"].as_u64().is_some());
    assert!(
        job["output_tail"]
            .as_array()
            .is_some_and(|lines| lines.iter().any(|line| line
                .as_str()
                .is_some_and(|line| line.contains("\"installed\":true")))),
        "job={job}"
    );

    assert!(fixture.server().join("mods/777/modinfo.lua").is_file());
    let (_, body) = serve.http("GET", "/api/mods", None);
    let mods = json_body(&body)["mods"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        mods.iter().any(|item| item["id"] == "777"
            && item["name"] == "Fake Mod"
            && item["installed"] == true),
        "mods={mods:?}"
    );
}

#[test]
fn mod_download_job_failure_keeps_output_tail() {
    let fixture = Fixture::new("modjob-fail");
    let fake = fixture.root.join("fake-dstjit");
    write_executable(
        &fake,
        "echo 'fake dstjit: workshop download failed' >&2\n\
         exit 1",
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[("DSTJIT_BIN", fake.to_str().unwrap())],
    );

    let (status, body) = serve.http("POST", "/api/mods/add", Some(r#"{"id":"888"}"#));
    assert_eq!(status, 202, "{body}");
    let job_id = json_body(&body)["job"]
        .as_str()
        .expect("job id")
        .to_string();
    let job = wait_for_json(
        &serve,
        &format!("/api/mods/jobs/{job_id}"),
        Duration::from_secs(10),
        |value| value["state"] == "failed",
    );
    assert_eq!(job["state"], "failed", "{job}");
    assert!(
        job["error"]
            .as_str()
            .is_some_and(|error| error.contains("workshop download failed")),
        "job={job}"
    );
    assert!(
        job["output_tail"]
            .as_array()
            .is_some_and(|lines| lines.iter().any(|line| line
                .as_str()
                .is_some_and(|line| line.contains("workshop download failed")))),
        "job={job}"
    );
    assert!(!fixture.server().join("mods/888").exists());
}

#[test]
fn mod_download_job_rejects_non_json_cli_output() {
    let fixture = Fixture::new("modjob-json");
    let fake = fixture.root.join("fake-dstjit");
    write_executable(&fake, "echo 'not a json object'\nexit 0");
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[("DSTJIT_BIN", fake.to_str().unwrap())],
    );

    let (status, body) = serve.http("POST", "/api/mods/add", Some(r#"{"id":"889"}"#));
    assert_eq!(status, 202, "{body}");
    let job_id = json_body(&body)["job"]
        .as_str()
        .expect("job id")
        .to_string();
    let job = wait_for_json(
        &serve,
        &format!("/api/mods/jobs/{job_id}"),
        Duration::from_secs(10),
        |value| value["state"] == "failed",
    );
    assert!(
        job["error"]
            .as_str()
            .is_some_and(|error| error.contains("--json")),
        "job={job}"
    );
}

#[test]
fn static_root_without_index_is_200_text() {
    let fixture = Fixture::new("static");
    let empty = fixture.root.join("empty-dist");
    fs::create_dir_all(&empty).unwrap();
    let serve = Serve::spawn(
        &fixture.server(),
        &fixture.saves_root(),
        &["--static-dir", empty.to_str().unwrap()],
    );
    let (status, body) = serve.http("GET", "/", None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("前端未构建"), "{body}");
    let (status, headers) = serve.headers("GET", "/");
    assert_eq!(status, 200);
    assert_eq!(
        headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
    assert_eq!(headers.get("pragma").map(String::as_str), Some("no-cache"));
}

#[test]
fn static_root_serves_index_when_built() {
    let fixture = Fixture::new("index");
    let dist = fixture.root.join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(dist.join("index.html"), "<h1>console</h1>\n").unwrap();
    let serve = Serve::spawn(
        &fixture.server(),
        &fixture.saves_root(),
        &["--static-dir", dist.to_str().unwrap()],
    );
    let (status, body) = serve.http("GET", "/", None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("console"), "{body}");
    let (status, headers) = serve.headers("GET", "/");
    assert_eq!(status, 200);
    assert_eq!(
        headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
}

#[test]
fn static_cache_headers_by_path() {
    let fixture = Fixture::new("cache");
    let dist = fixture.root.join("dist");
    fs::create_dir_all(dist.join("assets")).unwrap();
    fs::write(dist.join("index.html"), "<h1>console</h1>\n").unwrap();
    fs::write(dist.join("assets/app-1a2b3c4d.js"), "console.log(1)\n").unwrap();
    fs::write(dist.join("icon.png"), b"png").unwrap();
    fs::write(dist.join("app-1a2b3c4d.js"), "console.log(2)\n").unwrap();
    let serve = Serve::spawn(
        &fixture.server(),
        &fixture.saves_root(),
        &["--static-dir", dist.to_str().unwrap()],
    );

    let (status, headers) = serve.headers("GET", "/assets/app-1a2b3c4d.js");
    assert_eq!(status, 200);
    let cache = headers
        .get("cache-control")
        .map(String::as_str)
        .unwrap_or("");
    assert!(cache.contains("immutable"), "{cache}");
    assert!(cache.contains("max-age=31536000"), "{cache}");

    let (status, headers) = serve.headers("GET", "/app-1a2b3c4d.js");
    assert_eq!(status, 200);
    let cache = headers
        .get("cache-control")
        .map(String::as_str)
        .unwrap_or("");
    assert!(cache.contains("immutable"), "{cache}");

    let (status, headers) = serve.headers("GET", "/icon.png");
    assert_eq!(status, 200);
    assert_eq!(
        headers.get("cache-control").map(String::as_str),
        Some("public, max-age=300")
    );
}

#[test]
fn embedded_frontend_served_without_static_dir() {
    let fixture = Fixture::new("embedded");
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, headers) = serve.headers("GET", "/");
    assert_eq!(status, 200);
    let (status, body) = serve.http("GET", "/", None);
    assert_eq!(status, 200, "{body}");
    if env!("DSTJIT_WEB_EMBEDDED") == "1" {
        assert_eq!(
            headers.get("content-type").map(String::as_str),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(
            headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        assert_eq!(headers.get("pragma").map(String::as_str), Some("no-cache"));
        assert!(
            body.to_ascii_lowercase().contains("<!doctype html"),
            "{body}"
        );
        let start = body.find("/assets/").expect("index references /assets/");
        let rest = &body[start..];
        let end = rest
            .find(|ch: char| matches!(ch, '"' | '\'' | ' ' | '>' | '<'))
            .unwrap_or(rest.len());
        let asset = &rest[..end];
        let (status, headers) = serve.headers("GET", asset);
        assert_eq!(status, 200, "{asset}");
        let cache = headers
            .get("cache-control")
            .map(String::as_str)
            .unwrap_or("");
        assert!(cache.contains("immutable"), "{asset}: {cache}");
    } else {
        assert!(body.contains("前端未构建"), "{body}");
    }
}

#[test]
fn non_loopback_bind_logs_warn() {
    let fixture = Fixture::new("bind");
    let _spawn_guard = SERVE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let port = free_port();
    let server = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("serve")
        .arg("--dir")
        .arg(fixture.server())
        .arg("--bind")
        .arg(format!("0.0.0.0:{port}"))
        .arg("--saves-root")
        .arg(fixture.saves_root())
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

#[test]
fn system_api_reads_proc_per_request() {
    let fixture = Fixture::new_bare("systemapi");
    let proc_root = fixture.root.join("proc");
    fs::create_dir_all(&proc_root).unwrap();
    fs::write(proc_root.join("meminfo"), "MemTotal:       12345 kB\n").unwrap();
    fs::write(
        proc_root.join("stat"),
        "cpu  1 2 3\ncpu0 1 2 3\ncpu1 4 5 6\nintr 0\n",
    )
    .unwrap();
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[("DSTJIT_PROC_ROOT", proc_root.to_str().unwrap())],
    );
    let (status, body) = serve.http("GET", "/api/system", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["mem_total_kb"], 12345);
    assert_eq!(value["cpu_count"], 2);

    fs::write(proc_root.join("meminfo"), "MemTotal:       54321 kB\n").unwrap();
    fs::write(
        proc_root.join("stat"),
        "cpu  1 2 3\ncpu0 1 2 3\ncpu1 4 5 6\ncpu2 7 8 9\n",
    )
    .unwrap();
    let (status, body) = serve.http("GET", "/api/system", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["mem_total_kb"], 54321);
    assert_eq!(value["cpu_count"], 3);

    let real = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = real.http("GET", "/api/system", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert!(value["mem_total_kb"].as_u64().is_some_and(|kb| kb > 0));
    assert!(value["cpu_count"].as_u64().is_some_and(|count| count > 0));
}

fn saves_fixture(label: &str) -> Fixture {
    let fixture = Fixture::new_bare(label);
    for name in ["Cluster_A", "Cluster_B", "Cluster_C"] {
        fixture.add_cluster(
            name,
            "[GAMEPLAY]\nmax_players = 6\n[NETWORK]\ntick_rate = 30\n",
            &[("Master", true, "[SHARD]\nis_master = true\n")],
        );
    }
    fixture
}

#[test]
fn saves_list_apply_and_start_uses_active() {
    let fixture = saves_fixture("saves");
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    let lib = server.join("bin64/lib64/dstjit");
    let argv = lib.join("argv.txt");
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    // 干净的 HOME（如 GitHub runner）可能没有 ~/.klei；fixture 自备该目录，
    // 让相对 -conf_dir 能按真实文件系统解析再与 saves_root 比较。
    fs::create_dir_all(home.join(".klei")).unwrap();

    {
        let serve = Serve::spawn(&server, &saves_root, &["--history", "600"]);

        let (status, body) = serve.http("GET", "/api/saves", None);
        assert_eq!(status, 200, "{body}");
        let saves = json_body(&body).as_array().cloned().unwrap_or_default();
        assert_eq!(saves.len(), 3, "{saves:?}");
        assert!(saves.iter().all(|save| save["active"] == false));
        assert!(
            saves
                .iter()
                .all(|save| save["shards"][0]["name"] == "Master")
        );
        let (status, _) = serve.http("GET", "/api/saves/active", None);
        assert_eq!(status, 404);

        let (status, body) = serve.http(
            "POST",
            "/api/server/start",
            Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
        );
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("select a save first"), "{body}");
        assert!(!argv.exists(), "start before apply must not spawn");

        let (status, body) = serve.http("POST", "/api/saves/Cluster_A/apply", Some("{}"));
        assert_eq!(status, 200, "{body}");
        let applied = json_body(&body);
        assert_eq!(applied["active_cluster"], "Cluster_A");
        assert_eq!(applied["restart_required"], false);

        let (status, body) = serve.http("GET", "/api/saves/active", None);
        assert_eq!(status, 200, "{body}");
        assert_eq!(json_body(&body)["cluster"], "Cluster_A");

        let (_, body) = serve.http("GET", "/api/saves", None);
        let saves = json_body(&body).as_array().cloned().unwrap_or_default();
        assert_eq!(
            saves.iter().filter(|save| save["active"] == true).count(),
            1,
            "{saves:?}"
        );

        let (status, body) = serve.http(
            "POST",
            "/api/server/start",
            Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
        );
        assert_eq!(status, 200, "{body}");
        let first_argv = wait_for_text_containing(&argv, "-cluster Cluster_A");
        let line = first_argv
            .lines()
            .find(|line| line.contains("-cluster Cluster_A"))
            .unwrap();
        let conf_dir = arg_value(line, "-conf_dir").expect("conf_dir for custom saves-root");
        assert!(!Path::new(conf_dir).is_absolute(), "{conf_dir}");
        let resolved = home.join(".klei").join(conf_dir).canonicalize().unwrap();
        assert_eq!(resolved, saves_root.canonicalize().unwrap());
        let cwd = wait_for_text_containing(&lib.join("cwd.txt"), "bin64");
        assert_eq!(
            PathBuf::from(cwd.lines().last().unwrap())
                .canonicalize()
                .unwrap(),
            server.join("bin64").canonicalize().unwrap()
        );
        let (_, body) = serve.http("GET", "/api/saves", None);
        let saves = json_body(&body).as_array().cloned().unwrap_or_default();
        let active = saves
            .iter()
            .find(|save| save["cluster"] == "Cluster_A")
            .unwrap();
        assert_eq!(active["active"], true);
        assert_eq!(active["running"], true);

        let (status, body) = serve.http("POST", "/api/saves/Cluster_B/apply", Some("{}"));
        assert_eq!(status, 200, "{body}");
        let applied = json_body(&body);
        assert_eq!(applied["active_cluster"], "Cluster_B");
        assert_eq!(applied["restart_required"], true);
        assert!(
            applied["message"]
                .as_str()
                .is_some_and(|text| text.contains("restart")),
            "{applied}"
        );

        let (status, _) = serve.http(
            "POST",
            "/api/server/stop",
            Some(r#"{"graceful":true,"timeout_s":2}"#),
        );
        assert_eq!(status, 200);

        let (status, body) = serve.http(
            "POST",
            "/api/server/start",
            Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
        );
        assert_eq!(status, 200, "{body}");
        let argv_text = wait_for_text_containing(&argv, "-cluster Cluster_B");
        let line = argv_text
            .lines()
            .find(|line| line.contains("-cluster Cluster_B"))
            .unwrap();
        assert_eq!(arg_value(line, "-cluster"), Some("Cluster_B"));
        assert!(!Path::new(arg_value(line, "-conf_dir").unwrap()).is_absolute());
        let (status, _) = serve.http(
            "POST",
            "/api/server/stop",
            Some(r#"{"graceful":true,"timeout_s":2}"#),
        );
        assert_eq!(status, 200);
    }

    // 重启 serve 后 active 仍然保持。
    let serve = Serve::spawn(&server, &saves_root, &["--history", "600"]);
    let (status, body) = serve.http("GET", "/api/saves/active", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["cluster"], "Cluster_B");
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"all","skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let argv_text = wait_for_text_containing(&argv, "-cluster Cluster_B");
    assert!(
        argv_text
            .lines()
            .any(|line| line.contains("-cluster Cluster_B"))
    );
    let _ = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":true,"timeout_s":2}"#),
    );
}

#[test]
fn save_delete_removes_dir_clears_active_and_rejects_running() {
    let fixture = saves_fixture("saves-delete");
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    let serve = Serve::spawn(&server, &saves_root, &["--history", "600"]);

    // 非法名字 400，不存在 404。
    let (status, body) = serve.http("DELETE", "/api/saves/NotACluster", None);
    assert_eq!(status, 400, "{body}");
    let (status, body) = serve.http("DELETE", "/api/saves/Cluster_Missing", None);
    assert_eq!(status, 404, "{body}");

    // 未激活存档删除：目录消失，不影响 active。
    let (status, body) = serve.http("POST", "/api/saves/Cluster_A/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("DELETE", "/api/saves/Cluster_B", None);
    assert_eq!(status, 200, "{body}");
    let deleted = json_body(&body);
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["cluster"], "Cluster_B");
    assert_eq!(deleted["active_cleared"], false);
    assert!(!saves_root.join("Cluster_B").exists());
    let (status, body) = serve.http("GET", "/api/saves/active", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["cluster"], "Cluster_A");

    // 删除 active 存档：目录消失，active 清空且列表中消失。
    let (status, body) = serve.http("DELETE", "/api/saves/Cluster_A", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["active_cleared"], true);
    assert!(!saves_root.join("Cluster_A").exists());
    let (status, body) = serve.http("GET", "/api/saves/active", None);
    assert_eq!(status, 404, "{body}");
    let (_, body) = serve.http("GET", "/api/saves", None);
    let clusters: Vec<String> = json_body(&body)
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|save| save["cluster"].as_str().map(str::to_string))
        .collect();
    assert_eq!(clusters, vec!["Cluster_C".to_string()]);

    // 运行中的存档拒绝删除（409），目录保持。
    let (status, body) = serve.http("POST", "/api/saves/Cluster_C/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"puc","shard":"Master","skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("DELETE", "/api/saves/Cluster_C", None);
    assert_eq!(status, 409, "{body}");
    assert!(saves_root.join("Cluster_C").is_dir());
    let (status, _) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":false,"timeout_s":3}"#),
    );
    assert!(status == 200 || status == 409);
}

#[test]
fn spawn_uses_bin64_cwd_and_omits_conf_dir_for_default_saves_root() {
    let fixture = Fixture::new_bare("defaultsaves");
    let home = fixture.root.join("home");
    let cluster = home.join(".klei/DoNotStarveTogether/Cluster_Default");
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
    let server = fixture.server();
    let serve = Serve::spawn_no_saves(&server, &[], &[("HOME", home.to_str().unwrap())]);
    let (status, body) = serve.http("POST", "/api/saves/Cluster_Default/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let lib = server.join("bin64/lib64/dstjit");
    let argv = wait_for_text_containing(&lib.join("argv.txt"), "-cluster Cluster_Default");
    let line = argv
        .lines()
        .find(|line| line.contains("-cluster Cluster_Default"))
        .unwrap();
    assert!(arg_value(line, "-conf_dir").is_none(), "{line}");
    let cwd = wait_for_text_containing(&lib.join("cwd.txt"), "bin64");
    assert_eq!(
        PathBuf::from(cwd.lines().last().unwrap())
            .canonicalize()
            .unwrap(),
        server.join("bin64").canonicalize().unwrap()
    );
    let _ = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":true,"timeout_s":2}"#),
    );
}

#[test]
fn serve_creates_console_fifo_relays_cmd_and_cleans_up() {
    let fixture = Fixture::new_bare("consolefifo");
    fixture.add_cluster(
        "Cluster_Fifo",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let server = fixture.server();
    let entry = server.join("bin64").join(ENTRY);
    fs::write(
        &entry,
        "#!/bin/sh\n\
         while IFS= read -r line; do echo \"$line\" >> \"$(dirname \"$DSTJIT_CONFIG\")/stdin.txt\"; done\n",
    )
    .unwrap();
    fs::set_permissions(&entry, fs::Permissions::from_mode(0o755)).unwrap();

    let serve = Serve::spawn(&server, &fixture.saves_root(), &[]);
    let (status, _) = serve.http("POST", "/api/saves/Cluster_Fifo/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let lib = server.join("bin64/lib64/dstjit");
    let fifo = lib.join("console.Cluster_Fifo.Master");
    let channel = wait_for_json(
        &serve,
        "/api/console/shards",
        Duration::from_secs(5),
        |value| {
            value["shards"]
                .as_array()
                .and_then(|shards| shards.first())
                .is_some_and(|shard| shard["channel_ready"] == true)
        },
    );
    assert_eq!(channel["shards"][0]["channel_ready"], true);
    assert!(fifo.exists(), "fifo missing: {}", fifo.display());
    assert!(fs::metadata(&fifo).unwrap().file_type().is_fifo());

    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"hello from fifo","shard":"master","wait":false}"#),
    );
    assert_eq!(status, 200, "{body}");
    let stdin_text = wait_for_text_containing(&lib.join("stdin.txt"), "hello from fifo");
    assert!(stdin_text.contains("hello from fifo"), "{stdin_text}");

    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["shards"], json!(["Master"]));
    assert!(!fifo.exists(), "fifo not cleaned: {}", fifo.display());
    let (status, body) = serve.http("GET", "/api/console/shards", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["shards"][0]["channel_ready"], false);
}

#[test]
fn serve_refuses_foreign_fifo_and_does_not_delete_it() {
    let fixture = Fixture::new_bare("consoleforeign");
    fixture.add_cluster(
        "Cluster_Foreign",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let server = fixture.server();
    let lib = server.join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let fifo = lib.join("console.Cluster_Foreign.Master");
    let owner = PathBuf::from(format!("{}.owner", fifo.display()));
    mkfifo(&fifo);
    fs::write(&owner, std::process::id().to_string()).unwrap();

    let serve = Serve::spawn(&server, &fixture.saves_root(), &[]);
    let (status, _) = serve.http("POST", "/api/saves/Cluster_Foreign/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#),
    );
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("console channel"), "{body}");
    assert!(fifo.exists(), "foreign fifo was deleted");
    assert!(owner.exists(), "foreign owner file was deleted");
}

const CLUSTER_INI: &str = "; cluster comment\n[GAMEPLAY]\nmax_players = 6\npvp = false\nunknown_key = keep me\n[NETWORK]\ntick_rate = 30\ncluster_password = secret  # inline\n[SHARD]\nshard_enabled = true\ncluster_key = abc\n";
const SERVER_INI: &str = "; shard comment\n[SHARD]\nis_master = true\nbind_ip = 0.0.0.0\nunknown_shard = keep\n[ACCOUNT]\nencode_user_path = false\n";

#[test]
fn ini_preservation_and_negative_cases() {
    let fixture = Fixture::new_bare("ini");
    fixture.add_cluster("Cluster_A", CLUSTER_INI, &[("Master", true, SERVER_INI)]);
    let overrides = fixture
        .saves_root()
        .join("Cluster_A/Master/modoverrides.lua");
    fs::write(
        &overrides,
        "return {\n  [\"12345\"] = { enabled = true, configuration_options = { x = 1 } },\n}\n",
    )
    .unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let cluster_ini = fixture.saves_root().join("Cluster_A/cluster.ini");
    let server_ini = fixture.saves_root().join("Cluster_A/Master/server.ini");

    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/schema", None);
    assert_eq!(status, 200, "{body}");
    assert!(
        json_body(&body)["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field["key"] == "max_players"))
    );
    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/values", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["values"]["max_players"], 6);

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_A/values",
        Some(r#"{"values":{"max_players":10,"pvp":true}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let written = json_body(&body);
    assert_eq!(written["restart_required"], true);
    let backup = written["backup"].as_str().unwrap();
    assert!(
        backup.contains(".bak.") && Path::new(backup).exists(),
        "{backup}"
    );
    let expected = CLUSTER_INI
        .replace("max_players = 6", "max_players = 10")
        .replace("pvp = false", "pvp = true");
    assert_eq!(fs::read_to_string(&cluster_ini).unwrap(), expected);
    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/values", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["values"]["max_players"], 10);

    for (body, needle) in [
        (r#"{"values":{"cluster_key":"changed"}}"#, "只读"),
        (r#"{"values":{"max_players":0}}"#, "max_players"),
        (r#"{"values":{"tick_rate":1000}}"#, "tick_rate"),
        (r#"{"values":{"cluster_password":"new"}}"#, "confirm"),
    ] {
        let before = fs::read_to_string(&cluster_ini).unwrap();
        let (status, body) = serve.http("PUT", "/api/saves/Cluster_A/values", Some(body));
        assert_eq!(status, 400, "{body}");
        assert!(body.contains(needle), "{body}");
        assert_eq!(fs::read_to_string(&cluster_ini).unwrap(), before);
    }

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_A/values",
        Some(r#"{"values":{"cluster_password":"new"},"confirm":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let text = fs::read_to_string(&cluster_ini).unwrap();
    assert!(text.contains("cluster_password = new  # inline"), "{text}");

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_A/Master/values",
        Some(r#"{"values":{"bind_ip":"127.0.0.1","encode_user_path":true}}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        fs::read_to_string(&server_ini).unwrap(),
        SERVER_INI
            .replace("bind_ip = 0.0.0.0", "bind_ip = 127.0.0.1")
            .replace("encode_user_path = false", "encode_user_path = true")
    );

    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/Master/schema", None);
    assert_eq!(status, 200, "{body}");
    assert!(json_body(&body)["fields"].as_array().is_some_and(|fields| {
        fields
            .iter()
            .any(|field| field["key"] == "mod:12345:enabled")
    }));
    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/Master/values", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["values"]["mod:12345:enabled"], true);
    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_A/Master/values",
        Some(r#"{"values":{"mod:12345:enabled":false}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let text = fs::read_to_string(&overrides).unwrap();
    assert!(text.contains("enabled = false"), "{text}");
    assert!(text.contains("configuration_options = { x = 1 }"), "{text}");

    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/Master/schema", None);
    assert_eq!(status, 200, "{body}");
    let schema = json_body(&body);
    assert!(
        schema["fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field["key"] == "bind_ip"))
    );
    let (status, body) = serve.http("GET", "/api/saves/Cluster_A/Master/values", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["values"]["bind_ip"], "127.0.0.1");
}

fn zip_bytes(entries: &[(&str, &[u8])], symlinks: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Cursor;

    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    for (name, target) in symlinks {
        writer.add_symlink(*name, *target, options).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn save_upload_accepts_zip_and_enforces_limits() {
    let fixture = Fixture::new_bare("upload");
    let saves_root = fixture.saves_root();
    let serve = Serve::spawn(&fixture.server(), &saves_root, &[]);

    let cluster_ini = b"[GAMEPLAY]\nmax_players = 6\n";
    let server_ini = b"[SHARD]\nis_master = true\n";
    let payload = vec![7u8; 1_048_576];
    let good = zip_bytes(
        &[
            ("Cluster_Upload/cluster.ini", cluster_ini),
            ("Cluster_Upload/Master/server.ini", server_ini),
            ("Cluster_Upload/Master/save/data.bin", payload.as_slice()),
        ],
        &[],
    );
    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Upload.zip", &good);
    assert_eq!(status, 200, "{body}");
    let uploaded = json_body(&body);
    assert_eq!(uploaded["cluster"], "Cluster_Upload");
    assert_eq!(uploaded["files"], 3);
    assert!(uploaded["size_mb"].as_f64().is_some_and(|size| size > 0.0));
    assert_eq!(
        fs::read(saves_root.join("Cluster_Upload/cluster.ini")).unwrap(),
        cluster_ini
    );

    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Upload.zip", &good);
    assert_eq!(status, 409, "{body}");

    let replacement = zip_bytes(
        &[(
            "Cluster_Upload/cluster.ini",
            b"[GAMEPLAY]\nmax_players = 8\n",
        )],
        &[],
    );
    let (status, body) = serve.upload(
        "/api/saves/upload?overwrite=1",
        "Cluster_Upload.zip",
        &replacement,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        fs::read(saves_root.join("Cluster_Upload/cluster.ini")).unwrap(),
        b"[GAMEPLAY]\nmax_players = 8\n"
    );
    assert!(
        fs::read_dir(&saves_root)
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("Cluster_Upload.bak.")),
        "overwrite must keep a backup"
    );

    let traversal = zip_bytes(
        &[
            ("Cluster_Traversal/cluster.ini", cluster_ini),
            ("../evil.txt", b"evil"),
        ],
        &[],
    );
    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Traversal.zip", &traversal);
    assert_eq!(status, 400, "{body}");
    assert!(body.contains(".."), "{body}");

    let symlink = zip_bytes(
        &[("Cluster_Link/cluster.ini", cluster_ini)],
        &[("Cluster_Link/link", "../../etc/passwd")],
    );
    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Link.zip", &symlink);
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("符号链接"), "{body}");

    let missing = zip_bytes(&[("Cluster_Missing/Master/server.ini", server_ini)], &[]);
    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Missing.zip", &missing);
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("cluster.ini"), "{body}");

    let mut too_many: Vec<(&str, &[u8])> = Vec::with_capacity(20_001);
    too_many.push(("Cluster_Bomb/cluster.ini", cluster_ini));
    let names: Vec<String> = (0..20_000)
        .map(|index| format!("Cluster_Bomb/f{index}"))
        .collect();
    for name in &names {
        too_many.push((name.as_str(), b"".as_slice()));
    }
    let bomb = zip_bytes(&too_many, &[]);
    let (status, body) = serve.upload("/api/saves/upload", "Cluster_Bomb.zip", &bomb);
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("条目数"), "{body}");
    assert!(!saves_root.join("Cluster_Bomb").exists());
}

#[test]
fn save_mods_list_and_update_all_shards() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let fixture = Fixture::new("modopts");
    fixture.add_cluster(
        "Cluster_Console",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    let mods_dir = fixture.server().join("mods");
    let mod_dir = mods_dir.join("2001");
    fs::create_dir_all(&mod_dir).unwrap();
    fs::write(
        mod_dir.join("modinfo.lua"),
        r#"
name = "Options Mod"
configuration_options =
{
    { name = "amount", label = "Amount", default = 2, options = { 1, 5, 10 } },
    { name = "mode", label = "Mode", default = "easy",
      options = { { description = "Easy", value = "easy" },
                  { description = "Hard", value = "hard" } } },
    { name = "fast", label = "Fast", default = false, options = { true, false } },
    { name = "list", label = "List", multi = true, default = { "a" }, options = { "a", "b" } },
    { name = "color", label = "Color", default = "red", options = { "red", "blue" } },
}
"#,
    )
    .unwrap();

    let overrides_text = "-- header keep\nreturn {\n  -- first mod\n  [\"12345\"] = { enabled = false, configuration_options = { x = 1 } },\n  [\"2001\"] = { enabled = true, configuration_options = { amount = 5, mode = \"hard\", fast = false, list = { \"a\" }, legacy = \"keep\" }, unknown = \"keep\" }, -- tail\n  [\"4004\"] = { enabled = true },\n}\n";
    let master_dir = fixture.saves_root().join("Cluster_Console/Master");
    let caves_dir = fixture.saves_root().join("Cluster_Console/Caves");
    let master_overrides = master_dir.join("modoverrides.lua");
    let caves_overrides = caves_dir.join("modoverrides.lua");
    fs::write(&master_overrides, overrides_text).unwrap();
    fs::write(&caves_overrides, overrides_text).unwrap();

    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("GET", "/api/saves/Cluster_Console/mods", None);
    assert_eq!(status, 200, "{body}");
    let listing = json_body(&body);
    assert_eq!(listing["cluster"], "Cluster_Console");
    assert_eq!(listing["shards"], json!(["Caves", "Master"]));
    assert_eq!(listing["inconsistent"], false);
    let mods = listing["mods"].as_array().unwrap();
    let ids: Vec<&str> = mods.iter().filter_map(|item| item["id"].as_str()).collect();
    assert_eq!(ids, ["12345", "2001", "4004"], "{ids:?}");
    let options_mod = mods.iter().find(|item| item["id"] == "2001").unwrap();
    assert_eq!(options_mod["name"], "Options Mod");
    assert_eq!(options_mod["enabled"], true);
    assert_eq!(options_mod["installed"], true);
    let options = options_mod["options"].as_array().unwrap();
    let by_key = |key: &str| options.iter().find(|option| option["key"] == key).unwrap();
    assert_eq!(by_key("amount")["type"], "number");
    assert_eq!(by_key("amount")["range"], json!({"min": 1, "max": 10}));
    assert_eq!(by_key("mode")["type"], "select");
    assert_eq!(by_key("fast")["type"], "boolean");
    assert_eq!(by_key("list")["type"], "multi");
    assert_eq!(options_mod["values"]["amount"], 5);
    assert_eq!(options_mod["values"]["mode"], "hard");
    assert_eq!(options_mod["values"]["fast"], false);
    assert_eq!(options_mod["values"]["list"], json!(["a"]));
    assert_eq!(options_mod["values"]["color"], "red");
    let pending_mod = mods.iter().find(|item| item["id"] == "4004").unwrap();
    assert_eq!(pending_mod["installed"], false);
    assert_eq!(pending_mod["options"], json!([]));
    assert_eq!(pending_mod["values"], json!({}));
    assert!(pending_mod["name"].is_null(), "{pending_mod}");

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_Console/mods/2001",
        Some(
            r#"{"enabled":false,"options":{"amount":10,"mode":"easy","fast":true,"list":["a","b"],"color":"blue"}}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let written = json_body(&body);
    assert_eq!(written["ok"], true);
    assert_eq!(written["restart_required"], true);
    assert_eq!(written["shards"], json!(["Caves", "Master"]));
    assert_eq!(written["backups"].as_array().unwrap().len(), 2);
    let written_keys = written["written"].as_array().unwrap();
    for key in [
        "enabled",
        "options.amount",
        "options.mode",
        "options.fast",
        "options.list",
        "options.color",
    ] {
        assert!(
            written_keys.iter().any(|value| value.as_str() == Some(key)),
            "{written_keys:?}"
        );
    }
    let master_text = fs::read_to_string(&master_overrides).unwrap();
    let caves_text = fs::read_to_string(&caves_overrides).unwrap();
    assert_eq!(master_text, caves_text, "两个 shard 应写入相同内容");
    assert!(master_text.starts_with("-- header keep\n"), "{master_text}");
    assert!(master_text.contains("-- first mod"), "{master_text}");
    assert!(
        master_text
            .contains("[\"12345\"] = { enabled = false, configuration_options = { x = 1 } }"),
        "{master_text}"
    );
    assert!(master_text.contains("unknown = \"keep\""), "{master_text}");
    assert!(master_text.contains("-- tail"), "{master_text}");
    assert!(master_text.contains("enabled = false"), "{master_text}");
    assert!(master_text.contains("amount = 10"), "{master_text}");
    assert!(master_text.contains("mode = \"easy\""), "{master_text}");
    assert!(master_text.contains("fast = true"), "{master_text}");
    assert!(
        master_text.contains("list = { \"a\", \"b\" }"),
        "{master_text}"
    );
    assert!(master_text.contains("color = \"blue\""), "{master_text}");
    assert!(master_text.contains("legacy = \"keep\""), "{master_text}");
    assert!(!master_text.contains("amount = 5"), "{master_text}");

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_Console/mods/4004",
        Some(r#"{"enabled":false}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["ok"], true);
    for path in [&master_overrides, &caves_overrides] {
        let text = fs::read_to_string(path).unwrap();
        assert!(
            text.contains("[\"4004\"] = { enabled = false }"),
            "{}: {text}",
            path.display()
        );
    }

    let before = fs::read_to_string(&master_overrides).unwrap();
    for (path, body, needle) in [
        (
            "/api/saves/Cluster_Console/mods/4004",
            r#"{"options":{"amount":1}}"#,
            "模组未下载",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"options":{"nope":1}}"#,
            "未知 option key",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"options":{"amount":"x"}}"#,
            "类型不符",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"options":{"amount":999}}"#,
            "超出范围",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"options":{"mode":"nope"}}"#,
            "options",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"options":{"list":["nope"]}}"#,
            "options",
        ),
        (
            "/api/saves/Cluster_Console/mods/2001",
            r#"{"enabled":"yes"}"#,
            "bool",
        ),
    ] {
        let (status, body) = serve.http("PUT", path, Some(body));
        assert_eq!(status, 400, "{body}");
        assert!(body.contains(needle), "{body}");
        assert_eq!(fs::read_to_string(&master_overrides).unwrap(), before);
    }

    fs::write(
        &caves_overrides,
        overrides_text.replace("amount = 5", "amount = 10"),
    )
    .unwrap();
    let (status, body) = serve.http("GET", "/api/saves/Cluster_Console/mods", None);
    assert_eq!(status, 200, "{body}");
    let listing = json_body(&body);
    assert_eq!(listing["inconsistent"], true);
    assert_eq!(listing["inconsistent_shards"], json!(["Caves"]));
    let options_mod = listing["mods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "2001")
        .unwrap();
    assert_eq!(options_mod["mismatch"], json!(["Caves"]));

    fs::write(
        &caves_overrides,
        fs::read_to_string(&master_overrides).unwrap(),
    )
    .unwrap();
    fs::set_permissions(&caves_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_Console/mods/2001",
        Some(r#"{"enabled":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    assert_eq!(result["ok"], false);
    let errors = result["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["shard"], "Caves");
    assert_eq!(result["backups"].as_array().unwrap().len(), 1);
    let master_text = fs::read_to_string(&master_overrides).unwrap();
    assert!(
        master_text.contains("[\"2001\"] = { enabled = true"),
        "{master_text}"
    );
    fs::set_permissions(&caves_dir, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn save_mods_follow_cluster_language_branch_and_keep_stale_keys() {
    if ref_so().is_none() {
        eprintln!("skip: liblua51ref-gcc9.so missing");
        return;
    }
    let fixture = Fixture::new_bare("modlocale");
    fixture.add_cluster(
        "Cluster_Locale",
        "[NETWORK]\ncluster_language = zh\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    let mod_dir = fixture.server().join("mods/3001");
    fs::create_dir_all(&mod_dir).unwrap();
    let modinfo = r#"
local L = locale ~= "zh" and locale ~= "zhr"
name = L and "Locale Mod EN" or "Locale Mod ZH"
configuration_options = L and {
    { name = "en_only", label = "EN", default = 1, options = { 1, 2 } },
} or {
    { name = "zh_only", label = "ZH", default = 1, options = { 1, 2 } },
}
"#;
    fs::write(mod_dir.join("modinfo.lua"), modinfo).unwrap();

    let overrides_text = "-- keep header\nreturn {\n  [\"3001\"] = { enabled = true, configuration_options = { stale_en = 1 } },\n}\n";
    for shard in ["Master", "Caves"] {
        fs::write(
            fixture
                .saves_root()
                .join(format!("Cluster_Locale/{shard}/modoverrides.lua")),
            overrides_text,
        )
        .unwrap();
    }

    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("GET", "/api/saves/Cluster_Locale/mods", None);
    assert_eq!(status, 200, "{body}");
    let listing = json_body(&body);
    let module = listing["mods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "3001")
        .unwrap();
    assert_eq!(module["name"], "Locale Mod ZH", "{module}");
    let keys: Vec<&str> = module["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|option| option["key"].as_str())
        .collect();
    assert_eq!(keys, ["zh_only"], "{module}");

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_Locale/mods/3001",
        Some(r#"{"options":{"en_only":2}}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("当前语言分支"), "{body}");

    let (status, body) = serve.http(
        "PUT",
        "/api/saves/Cluster_Locale/mods/3001",
        Some(r#"{"options":{"zh_only":2}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let written = json_body(&body);
    assert_eq!(written["ok"], true, "{written}");
    assert_eq!(written["ignored_keys"], json!(["stale_en"]), "{written}");
    let text = fs::read_to_string(
        fixture
            .saves_root()
            .join("Cluster_Locale/Master/modoverrides.lua"),
    )
    .unwrap();
    assert!(text.starts_with("-- keep header\n"), "{text}");
    assert!(text.contains("stale_en = 1"), "旧分支 key 应保留: {text}");
    assert!(text.contains("zh_only = 2"), "{text}");
    assert_eq!(
        fs::read_to_string(mod_dir.join("modinfo.lua")).unwrap(),
        modinfo
    );
}

#[test]
fn mod_icons_convert_ktex_cache_and_report_urls() {
    let fixture = Fixture::new("modicons");
    let mods_dir = fixture.server().join("mods");
    for (id, name) in [("5001", "Tex Icon Mod"), ("5002", "No Icon Mod")] {
        let dir = mods_dir.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("modinfo.lua"), format!("name = \"{name}\"\n")).unwrap();
    }

    let mut tex = vec![0u8; 128];
    tex[..4].copy_from_slice(b"KTEX");
    tex[8..10].copy_from_slice(&4u16.to_le_bytes());
    tex[10..12].copy_from_slice(&4u16.to_le_bytes());
    let mut block = [0u8; 16];
    block[0] = 0xff;
    block[1] = 0xff;
    block[8..10].copy_from_slice(&0xf800u16.to_le_bytes());
    block[10..12].copy_from_slice(&0u16.to_le_bytes());
    tex.extend_from_slice(&block);
    fs::write(mods_dir.join("5001/modicon.tex"), tex).unwrap();

    let overrides =
        "return {\n  [\"5001\"] = { enabled = true },\n  [\"5002\"] = { enabled = false },\n}\n";
    fs::write(
        fixture
            .saves_root()
            .join("Cluster_Console/Master/modoverrides.lua"),
        overrides,
    )
    .unwrap();
    fs::write(
        fixture
            .saves_root()
            .join("Cluster_Console/Caves/modoverrides.lua"),
        overrides,
    )
    .unwrap();

    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("GET", "/api/saves/Cluster_Console/mods", None);
    assert_eq!(status, 200, "{body}");
    let listing = json_body(&body);
    let mods = listing["mods"].as_array().unwrap();
    for record in mods {
        assert!(
            record.get("icon_url").is_none(),
            "mod records must not embed icon_url: {record}"
        );
    }

    let (status, headers, png) = serve.bytes("/api/mods/5001/icon");
    assert_eq!(status, 200);
    assert_eq!(
        headers.get("content-type").map(String::as_str),
        Some("image/png")
    );
    let decoder = png::Decoder::new(std::io::Cursor::new(&png));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((frame.width, frame.height), (4, 4));
    assert_eq!(&pixels[..4], &[255, 0, 0, 255]);

    let db_path = fixture
        .server()
        .join("bin64/lib64/dstjit/serve.sqlite3");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let cached: Vec<u8> = conn
        .query_row("SELECT png FROM mod_icons WHERE id = '5001'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(cached, png);
    assert!(
        !fixture.server().join("bin64/lib64/dstjit/modicons").exists(),
        "modicons directory must not be written"
    );
    // 第二次命中 SQLite 缓存，返回同一份 PNG。
    let (status, _, second) = serve.bytes("/api/mods/5001/icon");
    assert_eq!(status, 200);
    assert_eq!(second, png);

    let (status, _, _) = serve.bytes("/api/mods/5002/icon");
    assert_eq!(status, 404);
    let (status, _, _) = serve.bytes("/api/mods/9999/icon");
    assert_eq!(status, 404);
    let (status, _, _) = serve.bytes("/api/mods/not-a-mod/icon");
    assert_eq!(status, 400);
}

#[test]
fn dstjit_json_config_api_validates_paths_and_preserves_unknown_keys() {
    let fixture = Fixture::new_bare("configapi");
    fixture.add_cluster(
        "Cluster_A",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let config = lib.join("dstjit.json");
    fs::write(
        &config,
        r#"{"lua_vm_type":"jit","disable_jit_when_server":false,"log_level":"info","custom_keep":7}"#,
    )
    .unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    let (status, body) = serve.http("GET", "/api/config/schema", None);
    assert_eq!(status, 200, "{body}");
    let schema = json_body(&body);
    let keys: Vec<&str> = schema["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|field| field["key"].as_str())
        .collect();
    for key in [
        "steamcmd",
        "server_dir",
        "saves_root",
        "lua_vm_type",
        "disable_jit_when_server",
        "disable_game_scripts_zip",
        "tick_probe",
        "fail_safe",
        "log_level",
        "signatures",
        "sentinel_dir",
        "relocations",
    ] {
        assert!(keys.contains(&key), "missing {key}: {keys:?}");
    }
    for field in schema["fields"].as_array().unwrap() {
        for key in ["label", "help"] {
            let text = field[key].as_str().unwrap_or("");
            assert!(
                !text.contains("上游"),
                "user-facing text contains 上游: {text}"
            );
            let lower = text.to_ascii_lowercase();
            for banned in ["bent", "fde", "pattern", "签名", "接管"] {
                assert!(
                    !lower.contains(banned),
                    "user-facing text contains {banned}: {text}"
                );
            }
        }
    }

    let (status, body) = serve.http("GET", "/api/config", None);
    assert_eq!(status, 200, "{body}");
    let current = json_body(&body);
    assert_eq!(current["exists"], true);
    assert_eq!(current["values"]["log_level"], "info");
    assert_eq!(current["values"]["lua_vm_type"], "jit");

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"log_level":"debug"}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    assert_eq!(result["written"], json!(["log_level"]));
    let backup = result["backup"].as_str().unwrap();
    assert!(
        backup.contains(".bak.") && Path::new(backup).exists(),
        "{backup}"
    );
    let value: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["log_level"], "debug");
    assert_eq!(value["custom_keep"], 7);

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"tick_probe":true}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["tick_probe"], true);

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"steamcmd":"/definitely/not/here/steamcmd"}}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(
        body.contains("steamcmd") && body.contains("路径不存在"),
        "{body}"
    );

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"server_dir":"/definitely/not/here/server"}}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("server_dir"), "{body}");

    let server_dir = fixture.server();
    let body = serde_json::to_string(&json!({
        "values": { "server_dir": server_dir.to_string_lossy() }
    }))
    .unwrap();
    let (status, body) = serve.http("PUT", "/api/config", Some(&body));
    assert_eq!(status, 200, "{body}");
    let write: Value = serde_json::from_str(&body).unwrap();
    assert!(write["written"].is_array(), "{body}");
    assert!(
        write["backups"].is_array(),
        "PUT /api/config 响应缺少 backups: {body}"
    );

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"relocations":{"a.lua":"b.lua"}}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["relocations"]["a.lua"], "b.lua");

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"log_level":"nope"}}"#),
    );
    assert_eq!(status, 400, "{body}");
    let (status, body) = serve.http("PUT", "/api/config", Some(r#"{"values":{"unknown":"x"}}"#));
    assert_eq!(status, 400, "{body}");
}

#[test]
fn cli_help_has_no_saves_or_config_commands() {
    let top = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("--help")
        .output()
        .expect("dstjit --help");
    let top = String::from_utf8_lossy(&top.stdout).into_owned();
    for banned in ["saves", "存档", "config/schema", "/api/config"] {
        assert!(
            !top.contains(banned),
            "top-level help contains {banned}: {top}"
        );
    }
    assert!(
        !top.lines()
            .any(|line| line.trim_start().starts_with("saves"))
    );

    for cmd in [
        "mod",
        "run",
        "cmd",
        "steam",
        "install",
        "uninstall",
        "status",
        "doctor",
        "sign",
        "verify",
        "check",
        "engine",
        "exports",
        "reset-sentinel",
        "plan",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dstjit"))
            .arg(cmd)
            .arg("--help")
            .output()
            .expect("subcommand help");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        for banned in ["saves", "存档", "config/schema", "/api/config"] {
            assert!(
                !text.contains(banned),
                "{cmd} --help contains {banned}: {text}"
            );
        }
    }

    let unknown = Command::new(env!("CARGO_BIN_EXE_dstjit"))
        .arg("saves")
        .arg("--help")
        .output()
        .expect("unknown subcommand");
    assert!(!unknown.status.success());
}

#[test]
fn console_shards_logs_and_cmd_contract() {
    let fixture = Fixture::new_bare("consolecmd");
    fixture.add_cluster(
        "Cluster_Multi",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let master_fifo = lib.join("console.Cluster_Multi.Master");
    let caves_fifo = lib.join("console.Cluster_Multi.Caves");
    let master_log = lib.join("DSTJIT_Cluster_Multi_Master.log");

    let (status, body) = serve.http("POST", "/api/saves/Cluster_Multi/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");

    let (status, body) = serve.http("GET", "/api/console/shards", None);
    assert_eq!(status, 200, "{body}");
    let listing = json_body(&body);
    assert_eq!(listing["cluster"], "Cluster_Multi");
    let shards = listing["shards"].as_array().unwrap();
    assert_eq!(shards.len(), 2);
    assert!(shards.iter().all(|shard| shard["channel_ready"] == false));
    assert!(shards.iter().all(|shard| shard["log_exists"] == false));
    assert!(
        shards
            .iter()
            .find(|shard| shard["name"] == "Master")
            .is_some_and(|shard| shard["log_path"]
                .as_str()
                .is_some_and(|path| path.ends_with("DSTJIT_Cluster_Multi_Master.log")))
    );

    let (status, body) = serve.http("GET", "/api/logs?shard=Master&lines=50", None);
    assert_eq!(status, 200, "{body}");
    let logs = json_body(&body);
    assert_eq!(logs["cluster"], "Cluster_Multi");
    assert_eq!(logs["shard"], "Master");
    assert!(
        logs["path"]
            .as_str()
            .is_some_and(|path| path.ends_with(".log"))
    );
    assert_eq!(logs["lines"], json!([]));

    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"c_save()","shard":"Caves"}"#),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(json_body(&body)["error"], "console channel not found");
    assert_eq!(json_body(&body)["shard"], "Caves");

    mkfifo(&master_fifo);
    let (status, body) = serve.http("GET", "/api/console/shards", None);
    assert_eq!(status, 200, "{body}");
    let shards = json_body(&body)["shards"].as_array().cloned().unwrap();
    let master = shards
        .iter()
        .find(|shard| shard["name"] == "Master")
        .unwrap();
    let caves = shards
        .iter()
        .find(|shard| shard["name"] == "Caves")
        .unwrap();
    assert_eq!(master["channel_ready"], true);
    assert_eq!(caves["channel_ready"], false);

    let reader = read_fifo_once(master_fifo.clone());
    thread::sleep(Duration::from_millis(100));
    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"c_save()","shard":"master","wait":false}"#),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    assert_eq!(result["error"], Value::Null);
    assert_eq!(result["sent"][0]["shard"], "Master");
    assert_eq!(result["sent"][0]["ok"], true);
    assert_eq!(reader.join().unwrap(), "c_save()\n");

    mkfifo(&caves_fifo);
    let master_reader = read_fifo_once(master_fifo.clone());
    let caves_reader = read_fifo_once(caves_fifo.clone());
    thread::sleep(Duration::from_millis(100));
    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"c_save()","shard":"all"}"#),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    let sent = result["sent"].as_array().cloned().unwrap();
    assert_eq!(sent.len(), 2, "{result}");
    assert_eq!(master_reader.join().unwrap(), "c_save()\n");
    assert_eq!(caves_reader.join().unwrap(), "c_save()\n");

    fs::write(&master_log, "old line\n").unwrap();
    let (status, body) = serve.http("GET", "/api/logs?shard=Master&lines=1", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["lines"], json!(["old line"]));

    let fifo_for_reader = master_fifo.clone();
    let log_for_reader = master_log.clone();
    let responder = thread::spawn(move || {
        let mut fifo = std::fs::OpenOptions::new()
            .read(true)
            .open(&fifo_for_reader)
            .unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(&mut fifo), &mut line)
            .expect("read command");
        let mut log = std::fs::OpenOptions::new()
            .append(true)
            .open(&log_for_reader)
            .unwrap();
        log.write_all(line.as_bytes()).unwrap();
    });
    thread::sleep(Duration::from_millis(100));
    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"c_save()","shard":"master","wait":true,"timeout_ms":3000}"#),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    assert_eq!(result["sent"][0]["lines"], json!(["c_save()"]));
    responder.join().unwrap();

    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"   ","shard":"master"}"#),
    );
    assert_eq!(status, 400, "{body}");
}

#[test]
fn start_stop_shard_granularity_contract() {
    let fixture = Fixture::new_bare("shardgranularity");
    fixture.add_cluster(
        "Cluster_Shards",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("POST", "/api/saves/Cluster_Shards/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");

    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master","Caves"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let started = json_body(&body);
    assert_eq!(started["shards"], json!(["Master", "Caves"]));
    assert_eq!(started["pids"].as_object().unwrap().len(), 2);

    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"shards":["Caves"],"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    let stopped = json_body(&body);
    assert_eq!(stopped["shards"], json!(["Caves"]));
    assert_eq!(stopped["last_exit"], Value::Null);
    let (_, body) = serve.http("GET", "/api/state", None);
    let state = json_body(&body);
    assert_eq!(state["running"], true);
    assert!(state["pids"]["Master"].as_u64().is_some());
    assert!(state["pids"].get("Caves").is_none(), "{state}");
    assert_eq!(state["last_exit"], Value::Null);

    // 已停的 shard 再停一次是幂等的。
    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"shards":["Caves"],"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["shards"], json!([]));

    // 运行中追加 Caves：只新增缺失 shard，run_id 与指标缓冲都不重置。
    let (_, body) = serve.http("GET", "/api/state", None);
    let state_before = json_body(&body);
    let run_id_before = state_before["run_id"].clone();
    let body = wait_for_json(
        &serve,
        "/api/metrics?window=600",
        Duration::from_secs(10),
        |value| {
            value["samples"]
                .as_array()
                .is_some_and(|samples| !samples.is_empty())
        },
    );
    let first_sample_t = body["samples"][0]["t"].clone();
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Caves"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let appended = json_body(&body);
    assert_eq!(appended["shards"], json!(["Master", "Caves"]));
    assert_eq!(appended["pids"].as_object().unwrap().len(), 2);
    let (_, body) = serve.http("GET", "/api/state", None);
    let state_after = json_body(&body);
    assert_eq!(state_after["run_id"], run_id_before, "{state_after}");
    assert!(state_after["pids"]["Master"].as_u64().is_some());
    assert!(state_after["pids"]["Caves"].as_u64().is_some());
    let (_, body) = serve.http("GET", "/api/metrics?window=600", None);
    let metrics = json_body(&body);
    assert!(
        metrics["samples"]
            .as_array()
            .is_some_and(|samples| samples.iter().any(|sample| sample["t"] == first_sample_t)),
        "append must not clear metrics: {metrics}"
    );

    // 已在运行的 shard、空数组、未知名字、重复名字都不允许追加。
    for body in [
        r#"{"vm":"jit","shards":["Caves"],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":[],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":["Nope"],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":["Caves","Caves"],"skip_sign":true}"#,
    ] {
        let (status, response) = serve.http("POST", "/api/server/start", Some(body));
        assert_eq!(status, 400, "{body} -> {response}");
    }

    // 停 Master = 停整个实例（此时 Caves 仍在运行）。
    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"shards":["Master"],"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    let stopped = json_body(&body);
    assert_eq!(stopped["shards"], json!(["Master", "Caves"]));
    assert!(stopped["last_exit"].is_object(), "{stopped}");
    let (_, body) = serve.http("GET", "/api/state", None);
    assert_eq!(json_body(&body)["running"], false);

    // 非法选择：缺 master / 空数组 / 未知名字 / 重复名字。
    for body in [
        r#"{"vm":"jit","shards":["Caves"],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":[],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":["Master","Nope"],"skip_sign":true}"#,
        r#"{"vm":"jit","shards":["Master","Master"],"skip_sign":true}"#,
    ] {
        let (status, response) = serve.http("POST", "/api/server/start", Some(body));
        assert_eq!(status, 400, "{body} -> {response}");
        assert!(response.contains("候选"), "{response}");
    }

    // 旧字段 shard 仍然兼容：master 只拉起 Master。
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shard":"master","skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let started = json_body(&body);
    assert_eq!(started["shards"], json!(["Master"]));
    assert_eq!(started["pids"].as_object().unwrap().len(), 1);

    let (status, body) = serve.http("POST", "/api/server/stop", Some(r#"{"shards":["Nope"]}"#));
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("候选"), "{body}");

    // 空 stop shards 等价于全部。
    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"shards":[],"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["shards"], json!(["Master"]));
    assert!(json_body(&body)["last_exit"].is_object());
}

fn players_fixture(label: &str) -> Fixture {
    let fixture = Fixture::new_bare(label);
    fixture.add_cluster(
        "Cluster_Players",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    fixture
}

#[test]
fn players_aggregate_resolve_give_kick_and_errors() {
    let fixture = players_fixture("players");
    install_entry_script(
        &fixture.server(),
        r#"#!/bin/sh
shard="$2"
case "$shard" in
  Master)
    players='[{"userid":"KU_master","name":"Alice","prefab":"wilson","admin":false,"onworld":true},{"userid":"KU_both","name":"Both","prefab":"wickerbottom","admin":false,"onworld":true}]'
    give_result='ERR_PLAYER'
    kick_result='ERR_PLAYER'
    ;;
  Caves)
    players='[{"userid":"KU_caves","name":"Bob","prefab":"wx78","admin":true,"onworld":true},{"userid":"KU_both","name":"Both","prefab":"wickerbottom","admin":false,"onworld":true},{"userid":"OU_76561198102028156","name":"Owner","prefab":"willow","admin":false,"onworld":true}]'
    give_result='OK'
    kick_result='OK'
    ;;
esac
give_count=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$DSTJIT_LOG_PATH.cmds"
  case "$line" in
    *DSTJIT_PLAYERS*) printf '%s\n' "DSTJIT_PLAYERS $players" >> "$DSTJIT_LOG_PATH" ;;
    *DSTJIT_GIVE*)
      give_count=$((give_count + 1))
      if [ "$shard" = "Caves" ] && [ "$give_count" -gt 1 ]; then result='PARTIAL 2/3'; else result="$give_result"; fi
      printf '%s\n' "DSTJIT_GIVE $result" >> "$DSTJIT_LOG_PATH" ;;
    *DSTJIT_KICK*) printf '%s\n' "DSTJIT_KICK $kick_result" >> "$DSTJIT_LOG_PATH" ;;
  esac
done
"#,
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("POST", "/api/saves/Cluster_Players/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master","Caves"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let master_cmds = lib.join("DSTJIT_Cluster_Players_Master.log.cmds");
    let caves_cmds = lib.join("DSTJIT_Cluster_Players_Caves.log.cmds");

    let (status, body) = serve.http("GET", "/api/players", None);
    assert_eq!(status, 200, "{body}");
    let players = json_body(&body);
    assert_eq!(players["shards"], json!(["Caves", "Master"]));
    assert_eq!(players["errors"], json!([]));
    let list = players["players"].as_array().unwrap();
    assert_eq!(list.len(), 5, "{players}");
    for player in list {
        assert!(player["shard"].as_str().is_some(), "{player}");
    }
    assert!(
        list.iter()
            .any(|player| player["userid"] == "KU_master" && player["shard"] == "Master")
    );
    assert!(
        list.iter()
            .any(|player| player["userid"] == "KU_caves" && player["shard"] == "Caves")
    );
    assert!(
        list.iter()
            .any(|player| player["userid"] == "OU_76561198102028156" && player["shard"] == "Caves")
    );

    let (status, body) = serve.http("GET", "/api/players?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    let single = json_body(&body);
    assert_eq!(single["shard"], "Master");
    assert!(
        single["players"]
            .as_array()
            .unwrap()
            .iter()
            .all(|player| player["shard"] == "Master")
    );

    // 提示 shard 写错，后端仍按玩家实际所在 shard 发到 Caves；OU_ 前缀必须通过白名单。
    let (status, body) = serve.http(
        "POST",
        "/api/players/give",
        Some(
            r#"{"userid":"OU_76561198102028156","prefab":"goldnugget","count":1,"shard":"Master"}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let given = json_body(&body);
    assert_eq!(given["result"], "OK");
    assert_eq!(given["shard"], "Caves");
    assert_eq!(given["prefab"], "goldnugget");
    let caves_cmd_log = wait_for_text_containing(&caves_cmds, "DSTJIT_GIVE");
    assert!(caves_cmd_log.contains("DSTJIT_GIVE"));
    let master_cmd_log = fs::read_to_string(&master_cmds).unwrap_or_default();
    assert!(
        !master_cmd_log.contains("DSTJIT_GIVE"),
        "give must not hit Master"
    );

    let (status, body) = serve.http(
        "POST",
        "/api/players/give",
        Some(r#"{"userid":"KU_caves","prefab":"axe","count":3}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["result"], "PARTIAL 2/3");

    let (status, body) = serve.http(
        "POST",
        "/api/players/give",
        Some(r#"{"userid":"KU_master","prefab":"axe","count":1,"shard":"Master"}"#),
    );
    assert_eq!(status, 200, "{body}");
    let given = json_body(&body);
    assert_eq!(given["result"], "ERR_PLAYER");
    assert_eq!(given["shard"], "Master");

    let (status, body) = serve.http(
        "POST",
        "/api/players/kick",
        Some(r#"{"userid":"OU_76561198102028156","shard":"Master"}"#),
    );
    assert_eq!(status, 200, "{body}");
    let kicked = json_body(&body);
    assert_eq!(kicked["result"], "OK");
    assert_eq!(kicked["shard"], "Caves");

    let (status, body) = serve.http(
        "POST",
        "/api/players/kick",
        Some(r#"{"userid":"KU_master","shard":"Master"}"#),
    );
    assert_eq!(status, 200, "{body}");
    let kicked = json_body(&body);
    assert_eq!(kicked["result"], "ERR_PLAYER");
    assert_eq!(kicked["shard"], "Master");

    let (status, body) = serve.http(
        "POST",
        "/api/players/give",
        Some(r#"{"userid":"KU_none","prefab":"axe","count":1}"#),
    );
    assert_eq!(status, 404, "{body}");
    assert_eq!(json_body(&body)["error"], "player not found in any shard");

    let (status, body) = serve.http(
        "POST",
        "/api/players/give",
        Some(r#"{"userid":"KU_both","prefab":"axe","count":1}"#),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(json_body(&body)["shards"], json!(["Caves", "Master"]));

    for payload in [
        r#"{"userid":"","prefab":"axe","count":1}"#,
        r#"{"userid":"KU_x","prefab":"axe","count":"1"}"#,
        r#"{"userid":"KU_x","prefab":"axe","count":0}"#,
        r#"{"userid":"KU_x","prefab":"axe","count":65}"#,
    ] {
        let (status, body) = serve.http("POST", "/api/players/give", Some(payload));
        assert_eq!(status, 400, "{payload} -> {body}");
    }
}

#[test]
fn players_aggregate_reports_missing_channel() {
    let fixture = players_fixture("playersmissing");
    install_entry_script(
        &fixture.server(),
        r#"#!/bin/sh
if [ "$2" = "Master" ]; then players='[{"userid":"KU_master","name":"Alice","prefab":"wilson","admin":false,"onworld":true}]'; else players='[]'; fi
while IFS= read -r line; do
  case "$line" in *DSTJIT_PLAYERS*) printf '%s\n' "DSTJIT_PLAYERS $players" >> "$DSTJIT_LOG_PATH" ;; esac
done
"#,
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, _) = serve.http("POST", "/api/saves/Cluster_Players/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master","Caves"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::remove_file(lib.join("console.Cluster_Players.Caves")).unwrap();

    let (status, body) = serve.http("GET", "/api/players", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["players"].as_array().unwrap().len(), 1);
    let errors = value["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(|error| error["shard"] == "Caves"
            && error["error"] == "console channel not found"),
        "{value}"
    );
}

#[test]
fn players_timeout_returns_504() {
    let fixture = players_fixture("playerstimeout");
    install_entry_script(
        &fixture.server(),
        "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, _) = serve.http("POST", "/api/saves/Cluster_Players/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let (status, body) = serve.http("GET", "/api/players?shard=Master", None);
    assert_eq!(status, 504, "{body}");
    assert_eq!(json_body(&body)["marker"], "DSTJIT_PLAYERS");
}

const FAKE_DSTJIT: &str = r#"#!/bin/sh
log=${DSTJIT_FAKE_LOG:?}
stdin_log=${DSTJIT_FAKE_STDIN:-/dev/null}
{
  printf 'args:'
  for arg in "$@"; do printf ' %s' "$arg"; done
  printf '\n'
} >> "$log"
if [ -n "${DSTJIT_FAKE_FAIL:-}" ] && [ -f "${DSTJIT_FAKE_FAIL}" ]; then
  echo "fake dstjit exploded" >&2
  exit 3
fi
case "$1" in
  mod)
    case "$2" in
      list)
        printf '%s\n' '{"mods":[{"id":"777","name":"Fake Mod","installed":true,"size_kb":3,"enabled":{"Master":true,"Caves":false},"configuration_options":{"Master":{"amount":1},"Caves":{}}}],"setup":["777"]}'
        ;;
      remove)
        printf '%s\n' '{"id":"777","removed_files":true,"setup_removed":true,"overrides_removed":{"Master":true,"Caves":true},"purge_overrides":true,"errors":[]}'
        ;;
      *)
        echo "unexpected mod subcommand" >&2
        exit 2
        ;;
    esac
    ;;
  cmd)
    cat > "$stdin_log"
    printf '%s\n' '{"ok":true,"shard":"Master","returncode":0,"lines":["fake-console-out"]}'
    ;;
  *)
    echo "unexpected command" >&2
    exit 2
    ;;
esac
"#;

#[test]
fn serve_calls_dstjit_cli_via_path_when_proc_exe_is_deleted() {
    let fixture = Fixture::new("cli-fallback");
    let fake_dir = fixture.root.join("fakebin");
    fs::create_dir_all(&fake_dir).unwrap();
    let fake = fake_dir.join("dstjit");
    fs::write(&fake, FAKE_DSTJIT).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let args_log = fixture.root.join("fake-args.log");
    let stdin_log = fixture.root.join("fake-stdin.txt");
    let fail_flag = fixture.root.join("fake-fail");
    let serve_bin = fixture.root.join("dstjit-running");
    fs::copy(env!("CARGO_BIN_EXE_dstjit"), &serve_bin).unwrap();
    fs::set_permissions(&serve_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let path = format!(
        "{}:{}",
        fake_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let serve = Serve::spawn_bin(
        &serve_bin,
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("PATH", &path),
            ("DSTJIT_FAKE_LOG", args_log.to_str().unwrap()),
            ("DSTJIT_FAKE_STDIN", stdin_log.to_str().unwrap()),
            ("DSTJIT_FAKE_FAIL", fail_flag.to_str().unwrap()),
        ],
    );
    // 删掉正在运行的 serve 可执行文件：/proc/self/exe 变成 "(deleted)"，
    // dstjit_bin() 必须回退到 PATH 前置的假 dstjit。
    fs::remove_file(&serve_bin).unwrap();

    let (status, body) = serve.http("POST", "/api/saves/Cluster_Console/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");

    let (status, body) = serve.http("GET", "/api/mods", None);
    assert_eq!(status, 200, "{body}");
    let mods = json_body(&body)["mods"].as_array().cloned().unwrap();
    assert_eq!(mods.len(), 1, "{mods:?}");
    let record = &mods[0];
    assert_eq!(record["id"], "777");
    assert_eq!(record["name"], "Fake Mod");
    assert_eq!(record["size_kb"], 3);
    assert_eq!(record["enabled"]["Master"], true);
    assert_eq!(record["installed"], true);
    assert!(
        record.get("icon_url").is_none(),
        "mod record must not embed icon_url: {record}"
    );

    let (status, body) = serve.http(
        "DELETE",
        "/api/mods/777?purge_overrides=true&shard=all",
        None,
    );
    assert_eq!(status, 200, "{body}");
    let deleted = json_body(&body);
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["id"], "777");
    assert_eq!(deleted["removed"], true);
    assert_eq!(deleted["purged"], json!(["Caves", "Master"]));

    let (status, body) = serve.http(
        "POST",
        "/api/console/cmd",
        Some(r#"{"text":"print(1)","shard":"master","wait":true,"timeout_ms":1500}"#),
    );
    assert_eq!(status, 200, "{body}");
    let console = json_body(&body);
    assert_eq!(console["sent"][0]["shard"], "Master");
    assert_eq!(console["sent"][0]["ok"], true);
    assert_eq!(console["sent"][0]["lines"], json!(["fake-console-out"]));
    assert_eq!(console["error"], Value::Null);

    let server = fixture.server();
    let cluster = fixture.saves_root().join(CLUSTER);
    let args = fs::read_to_string(&args_log).unwrap();
    for expected in [
        format!(
            "args: mod list --dir {} --cluster {} --json",
            server.display(),
            cluster.display()
        ),
        format!(
            "args: mod remove 777 --dir {} --purge-overrides --cluster {} --shard all --json",
            server.display(),
            cluster.display()
        ),
        format!(
            "args: cmd --json --text-file - --dir {} --cluster {} --shard Master --wait --timeout 1500ms",
            server.display(),
            cluster.display()
        ),
    ] {
        assert!(args.contains(&expected), "missing `{expected}` in:\n{args}");
    }
    assert_eq!(fs::read_to_string(&stdin_log).unwrap(), "print(1)");

    // CLI 失败时 serve 必须透出 stderr 尾部。
    fs::write(&fail_flag, b"1").unwrap();
    let (status, body) = serve.http("GET", "/api/mods", None);
    assert_eq!(status, 500, "{body}");
    assert!(body.contains("fake dstjit exploded"), "{body}");
}

#[test]
fn items_api_reads_catalog_and_reports_missing() {
    let fixture = Fixture::new_bare("items");
    let catalog = fixture.root.join("items.json");
    fs::write(
        &catalog,
        r#"{"items":[{"prefab":"axe","name_en":"Axe","name_zh":"斧头","icon":"axe","atlas":"inventoryimages","uv":[0,0,1,1]},{"prefab":"torch","name_en":"Torch","name_zh":"火炬","icon":"torch","atlas":"inventoryimages","uv":[0,0,1,1]}]}"#,
    )
    .unwrap();
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[("DSTJIT_ITEMS_CATALOG", catalog.to_str().unwrap())],
    );
    let (status, body) = serve.http("GET", "/api/items", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["count"], 2);
    assert_eq!(value["items"][0]["prefab"], "axe");

    let missing = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[(
            "DSTJIT_ITEMS_CATALOG",
            "/definitely/not/here/items_catalog.json",
        )],
    );
    let (status, body) = missing.http("GET", "/api/items", None);
    assert_eq!(status, 500, "{body}");
    assert!(body.contains("items catalog"), "{body}");

    let default = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = default.http("GET", "/api/items", None);
    assert_eq!(status, 200, "{body}");
    assert!(json_body(&body)["count"].as_u64().is_some_and(|n| n > 1000));
}

#[test]
fn connect_info_uses_ini_and_advertise_ip() {
    let fixture = Fixture::new_bare("connect");
    fixture.add_cluster(
        "Cluster_Connect",
        "[GAMEPLAY]\nmax_players = 8\n[NETWORK]\ncluster_name = My World\n",
        &[(
            "Master",
            true,
            "[SHARD]\nis_master = true\nmaster_port = 11001\n",
        )],
    );
    fixture.add_cluster(
        "Cluster_Fallback",
        "[GAMEPLAY]\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let serve = Serve::spawn(
        &fixture.server(),
        &fixture.saves_root(),
        &["--advertise-ip", "192.168.1.10"],
    );

    let (status, _) = serve.http("POST", "/api/saves/Cluster_Connect/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http("GET", "/api/connect", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["cluster"], "Cluster_Connect");
    assert_eq!(value["world_name"], "My World");
    assert_eq!(value["ip"], "192.168.1.10");
    assert_eq!(value["port"], 11001);
    assert_eq!(value["command"], "c_connect(\"192.168.1.10\", 11001)");
    assert_eq!(value["max_players"], 8);
    assert_eq!(value["shard"], "Master");

    let (status, _) = serve.http("POST", "/api/saves/Cluster_Fallback/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http("GET", "/api/connect", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["world_name"], "Cluster_Fallback");
    assert_eq!(value["port"], 10998);
    assert_eq!(value["max_players"], 6);
}

#[test]
fn schedules_crud_preview_and_persistence() {
    let fixture = Fixture::new_bare("schedules");
    fixture.add_cluster(
        "Cluster_Sched",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let server = fixture.server();
    let saves_root = fixture.saves_root();
    {
        let serve = Serve::spawn(&server, &saves_root, &[]);
        let (status, body) = serve.http(
            "POST",
            "/api/schedules",
            Some(
                r#"{"name":"每天凌晨存档","cron":"0 4 * * *","script":"c_save()","target":{"shard":"master"},"enabled":true}"#,
            ),
        );
        assert_eq!(status, 200, "{body}");
        let created = json_body(&body);
        let id = created["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("sch_"), "{created}");
        assert_eq!(id.len(), 12, "{created}");
        assert_eq!(created["type"], "lua");
        assert!(created["next_run"].as_i64().is_some_and(|t| t > 0));
        assert_eq!(created["last_run"], Value::Null);

        let (status, body) = serve.http("GET", "/api/schedules", None);
        assert_eq!(status, 200, "{body}");
        assert_eq!(json_body(&body)["schedules"].as_array().unwrap().len(), 1);

        let (status, body) = serve.http(
            "PUT",
            &format!("/api/schedules/{id}"),
            Some(r#"{"name":"改名","cron":"*/5 * * * *","enabled":false}"#),
        );
        assert_eq!(status, 200, "{body}");
        let updated = json_body(&body);
        assert_eq!(updated["name"], "改名");
        assert_eq!(updated["cron"], "*/5 * * * *");
        assert_eq!(updated["enabled"], false);
        assert_eq!(updated["next_run"], Value::Null);
        assert!(updated["updated_at"].as_i64().is_some());

        let (status, body) = serve.http(
            "PUT",
            &format!("/api/schedules/{id}"),
            Some(r#"{"enabled":true}"#),
        );
        assert_eq!(status, 200, "{body}");
        let updated = json_body(&body);
        assert_eq!(updated["enabled"], true);
        assert!(updated["next_run"].as_i64().is_some_and(|t| t > 0));
        assert_eq!(updated["script"], "c_save()");

        for payload in [
            r#"{"name":"bad","cron":"not a cron","script":"c_save()","target":{"shard":"master"}}"#,
            r#"{"name":"bad","cron":"","script":"c_save()","target":{"shard":"master"}}"#,
            r#"{"name":"bad","cron":"0 4 * * *","script":"c_save()","target":{"shard":"master"},"type":"shell"}"#,
            r#"{"name":"","cron":"0 4 * * *","script":"c_save()","target":{"shard":"master"}}"#,
        ] {
            let (status, body) = serve.http("POST", "/api/schedules", Some(payload));
            assert_eq!(status, 400, "{payload} -> {body}");
        }

        let (status, body) = serve.http(
            "GET",
            "/api/schedules/preview?cron=0%204%20*%20*%20*&count=3",
            None,
        );
        assert_eq!(status, 200, "{body}");
        let next = json_body(&body)["next"].as_array().cloned().unwrap();
        assert_eq!(next.len(), 3);
        let times: Vec<i64> = next.iter().map(|t| t.as_i64().unwrap()).collect();
        assert!(times[0] < times[1] && times[1] < times[2], "{times:?}");

        let (status, _) = serve.http(
            "GET",
            "/api/schedules/preview?cron=*%20*%20*%20*&count=11",
            None,
        );
        assert_eq!(status, 400);
        let (status, body) = serve.http("GET", "/api/schedules/preview?cron=bad&count=3", None);
        assert_eq!(status, 400, "{body}");
        assert_eq!(json_body(&body)["error"], "invalid cron");

        let (status, _) = serve.http("DELETE", &format!("/api/schedules/{id}"), None);
        assert_eq!(status, 200);
        let (_, body) = serve.http("GET", "/api/schedules", None);
        assert_eq!(json_body(&body)["schedules"].as_array().unwrap().len(), 0);

        let (status, body) = serve.http(
            "POST",
            "/api/schedules",
            Some(
                r#"{"name":"持久化","cron":"0 4 * * *","script":"c_save()","target":{"shard":"master"}}"#,
            ),
        );
        assert_eq!(status, 200, "{body}");
    }

    let serve = Serve::spawn(&server, &saves_root, &[]);
    let (status, body) = serve.http("GET", "/api/schedules", None);
    assert_eq!(status, 200, "{body}");
    let list = json_body(&body)["schedules"].as_array().cloned().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "持久化");
    assert!(list[0]["next_run"].as_i64().is_some());
}

#[test]
fn schedules_run_now_skipped_disabled_and_triggered() {
    let fixture = Fixture::new_bare("schedrun");
    fixture.add_cluster(
        "Cluster_Sched",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[
            ("Master", true, "[SHARD]\nis_master = true\n"),
            ("Caves", false, "[SHARD]\nis_master = false\n"),
        ],
    );
    install_entry_script(
        &fixture.server(),
        "#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$DSTJIT_LOG_PATH.stdin\"; done\n",
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, _) = serve.http("POST", "/api/saves/Cluster_Sched/apply", Some("{}"));
    assert_eq!(status, 200);
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master","Caves"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");

    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    fs::remove_file(lib.join("console.Cluster_Sched.Caves")).unwrap();

    let (status, body) = serve.http(
        "POST",
        "/api/schedules",
        Some(
            r#"{"name":"run-now","cron":"0 4 * * *","script":"local x=1\nc_save();","target":{"shard":"master"}}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let run_id = json_body(&body)["id"].as_str().unwrap().to_string();
    let next_before = json_body(&body)["next_run"].as_i64();

    let (status, body) = serve.http("POST", &format!("/api/schedules/{run_id}/run"), Some("{}"));
    assert_eq!(status, 200, "{body}");
    let run_result = json_body(&body);
    assert_eq!(run_result["status"], "ok");
    assert_eq!(run_result["error"], Value::Null);
    let stdin = wait_for_text_containing(
        &lib.join("DSTJIT_Cluster_Sched_Master.log.stdin"),
        "local x=1; c_save()",
    );
    assert!(stdin.contains("local x=1; c_save()"), "{stdin}");

    let (_, body) = serve.http("GET", "/api/schedules", None);
    let record = json_body(&body)["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"] == run_id)
        .cloned()
        .unwrap();
    assert_eq!(record["last_run"]["status"], "ok");
    assert_eq!(record["next_run"].as_i64(), next_before);

    // Caves 没有 FIFO：run-now 记 skipped。
    let (status, body) = serve.http(
        "POST",
        "/api/schedules",
        Some(
            r#"{"name":"missing-channel","cron":"0 4 * * *","script":"c_save()","target":{"shard":"Caves"}}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let missing_id = json_body(&body)["id"].as_str().unwrap().to_string();
    let (status, body) = serve.http(
        "POST",
        &format!("/api/schedules/{missing_id}/run"),
        Some("{}"),
    );
    assert_eq!(status, 200, "{body}");
    let result = json_body(&body);
    assert_eq!(result["status"], "skipped");
    assert_eq!(result["error"], "console channel not found");
    let (_, body) = serve.http("GET", "/api/schedules", None);
    let record = json_body(&body)["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"] == missing_id)
        .cloned()
        .unwrap();
    assert_eq!(record["last_run"]["status"], "skipped");
    assert_eq!(record["last_run"]["error"], "console channel not found");

    // disabled 的每秒任务不应触发。
    let (status, body) = serve.http(
        "POST",
        "/api/schedules",
        Some(
            r#"{"name":"disabled","cron":"* * * * * *","script":"c_save()","target":{"shard":"master"},"enabled":false}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let disabled_id = json_body(&body)["id"].as_str().unwrap().to_string();
    thread::sleep(Duration::from_millis(2100));
    let (_, body) = serve.http("GET", "/api/schedules", None);
    let record = json_body(&body)["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"] == disabled_id)
        .cloned()
        .unwrap();
    assert_eq!(record["last_run"], Value::Null);

    // 每秒任务在 ~2s 内触发并更新 next_run。
    let (status, body) = serve.http(
        "POST",
        "/api/schedules",
        Some(
            r#"{"name":"every-second","cron":"* * * * * *","script":"c_save()","target":{"shard":"master"}}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let every_id = json_body(&body)["id"].as_str().unwrap().to_string();
    let triggered = wait_for_json(&serve, "/api/schedules", Duration::from_secs(4), |value| {
        value["schedules"]
            .as_array()
            .and_then(|list| {
                list.iter()
                    .find(|record| record["id"].as_str() == Some(every_id.as_str()))
            })
            .is_some_and(|record| record["last_run"].is_object())
    });
    let record = triggered["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"].as_str() == Some(every_id.as_str()))
        .cloned()
        .unwrap();
    assert_eq!(record["last_run"]["status"], "ok");
    assert!(record["next_run"].as_i64().is_some_and(|t| t > 0));
}

#[test]
fn mod_queue_progress_dedup_cancel_all_and_schema() {
    let fixture = Fixture::new("modqueue-flow");
    let fake = queue_fake_dstjit(&fixture.root);
    let queue_log = fixture.root.join("queue.log");
    write_queue_config(
        &fixture.server(),
        r#""max_parallel":1,"retry":0,"idle_timeout_s":30,"max_duration_s":600,"order":"fifo","validate_on_update":true,"persist":true,"keep_failed_staging":true"#,
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("QUEUE_LOG", queue_log.to_str().unwrap()),
        ],
    );

    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["701","701"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 1);
    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["701"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 0, "running id must be deduped");

    let progress = wait_for_json(&serve, "/api/mods/queue", Duration::from_secs(5), |value| {
        value["running"]["percent"].as_f64() == Some(12.3)
    });
    assert_eq!(progress["running"]["id"], "701");
    assert_eq!(progress["running"]["action"], "download");
    assert!(progress["running"]["started_at"].as_u64().is_some());
    assert!(progress["running"]["last_progress_at"].as_u64().is_some());
    assert!(progress["running"]["deadline"].as_u64().is_some());

    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["702","703"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 2);
    let (status, body) = serve.http("DELETE", "/api/mods/queue/703", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["cancelled"], true);
    let queue = json_body(&serve.http("GET", "/api/mods/queue", None).1);
    assert!(
        queue["pending"]
            .as_array()
            .is_some_and(|pending| pending.iter().all(|item| item["id"] != "703")),
        "{queue}"
    );

    let completed = wait_for_json(
        &serve,
        "/api/mods/queue",
        Duration::from_secs(10),
        |value| {
            value["stats"]["done"].as_u64() == Some(1)
                && value["stats"]["failed"].as_u64() == Some(1)
        },
    );
    let recent = completed["recent"].as_array().cloned().unwrap_or_default();
    assert!(
        recent
            .iter()
            .any(|item| item["id"] == "701" && item["state"] == "succeeded"),
        "{completed}"
    );
    let failed = recent
        .iter()
        .find(|item| item["id"] == "702")
        .expect("failed recent");
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| error.contains("bad download")),
        "{failed}"
    );

    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"update","all":true}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 2, "{body}");
    wait_for_json(
        &serve,
        "/api/mods/queue",
        Duration::from_secs(10),
        |value| value["stats"]["done"].as_u64() == Some(3),
    );

    let (status, body) = serve.http("GET", "/api/config/schema", None);
    assert_eq!(status, 200, "{body}");
    let schema = json_body(&body);
    let fields = schema["fields"].as_array().unwrap();
    let by_key = |key: &str| {
        fields
            .iter()
            .find(|field| field["key"] == key)
            .unwrap_or_else(|| panic!("missing {key} in schema"))
    };
    assert_eq!(by_key("mods_queue.max_parallel")["default"], 1);
    assert_eq!(by_key("mods_queue.max_parallel")["range"]["min"], 1);
    assert_eq!(by_key("mods_queue.max_parallel")["range"]["max"], 4);
    assert_eq!(by_key("mods_queue.retry")["default"], 1);
    assert_eq!(by_key("mods_queue.idle_timeout_s")["default"], 300);
    assert_eq!(by_key("mods_queue.max_duration_s")["default"], 3600);
    assert_eq!(by_key("mods_queue.order")["default"], "fifo");
    assert_eq!(by_key("mods_queue.validate_on_update")["default"], true);
    assert_eq!(by_key("mods_queue.persist")["default"], true);
    assert_eq!(by_key("mods_queue.keep_failed_staging")["default"], true);

    let (status, body) = serve.http(
        "PUT",
        "/api/config",
        Some(r#"{"values":{"mods_queue.max_parallel":2}}"#),
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("GET", "/api/config", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["values"]["mods_queue.max_parallel"], 2);
    let raw = fs::read_to_string(fixture.server().join("bin64/lib64/dstjit/dstjit.json")).unwrap();
    let saved: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(saved["mods_queue"]["max_parallel"], 2, "{raw}");

    let (status, body) = serve.http("DELETE", "/api/mods/queue", None);
    assert_eq!(status, 200, "{body}");
    assert!(json_body(&body)["cleared"].as_u64().is_some());
}

#[test]
fn mod_queue_idle_timeout_retries_at_tail() {
    let fixture = Fixture::new("modqueue-retry");
    let fake = queue_fake_dstjit(&fixture.root);
    let queue_log = fixture.root.join("queue.log");
    write_queue_config(
        &fixture.server(),
        r#""max_parallel":1,"retry":1,"idle_timeout_s":1,"max_duration_s":600,"order":"fifo","validate_on_update":true,"persist":true,"keep_failed_staging":true"#,
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("QUEUE_LOG", queue_log.to_str().unwrap()),
        ],
    );

    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["704","101","102"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 3);

    let done = wait_for_json(
        &serve,
        "/api/mods/queue",
        Duration::from_secs(20),
        |value| {
            value["stats"]["failed"].as_u64() == Some(1)
                && value["stats"]["done"].as_u64() == Some(2)
        },
    );
    let recent = done["recent"].as_array().cloned().unwrap_or_default();
    let failed = recent
        .iter()
        .find(|item| item["id"] == "704")
        .expect("704 failed after retry");
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| error.contains("没有新进度事件")),
        "{failed}"
    );

    let calls: Vec<String> = fs::read_to_string(&queue_log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .filter(|line| line.starts_with("add ") || line.starts_with("update "))
        .collect();
    assert_eq!(
        calls,
        vec!["add 704", "add 101", "add 102", "add 704"],
        "retry must go to the queue tail"
    );
}

#[test]
fn mod_queue_max_duration_kills_continuous_progress() {
    let fixture = Fixture::new("modqueue-maxtime");
    let fake = queue_fake_dstjit(&fixture.root);
    let queue_log = fixture.root.join("queue.log");
    write_queue_config(
        &fixture.server(),
        r#""max_parallel":1,"retry":0,"idle_timeout_s":5,"max_duration_s":1,"order":"fifo","validate_on_update":true,"persist":true,"keep_failed_staging":true"#,
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("QUEUE_LOG", queue_log.to_str().unwrap()),
        ],
    );
    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["705"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    let failed = wait_for_json(
        &serve,
        "/api/mods/queue",
        Duration::from_secs(10),
        |value| value["stats"]["failed"].as_u64() == Some(1),
    );
    let recent = failed["recent"].as_array().cloned().unwrap_or_default();
    let item = recent
        .iter()
        .find(|item| item["id"] == "705")
        .expect("705 recent");
    assert!(
        item["error"]
            .as_str()
            .is_some_and(|error| error.contains("总时长超过 1s")),
        "{item}"
    );
}

#[test]
fn mod_queue_pending_survives_restart() {
    let fixture = Fixture::new("modqueue-persist");
    let fake = queue_fake_dstjit(&fixture.root);
    let queue_log = fixture.root.join("queue.log");
    write_queue_config(
        &fixture.server(),
        r#""max_parallel":1,"retry":0,"idle_timeout_s":30,"max_duration_s":600,"order":"fifo","validate_on_update":true,"persist":true,"keep_failed_staging":true"#,
    );
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("QUEUE_LOG", queue_log.to_str().unwrap()),
        ],
    );
    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"download","ids":["703","101"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    assert_eq!(json_body(&body)["queued"], 2);

    let db_path = fixture
        .server()
        .join("bin64/lib64/dstjit/serve.sqlite3");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut persisted = false;
    while Instant::now() < deadline {
        if let Ok(conn) = rusqlite::Connection::open(&db_path)
            && let Ok(mut stmt) = conn.prepare("SELECT id FROM modqueue_pending ORDER BY seq")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0))
        {
            let ids: Vec<String> = rows.flatten().collect();
            if ids == ["101"] {
                persisted = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(persisted, "pending not persisted in serve.sqlite3");
    drop(serve);

    let restarted = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("QUEUE_LOG", queue_log.to_str().unwrap()),
        ],
    );
    let done = wait_for_json(
        &restarted,
        "/api/mods/queue",
        Duration::from_secs(10),
        |value| value["stats"]["done"].as_u64() == Some(1),
    );
    let recent = done["recent"].as_array().cloned().unwrap_or_default();
    assert!(
        recent
            .iter()
            .any(|item| item["id"] == "101" && item["state"] == "succeeded"),
        "{done}"
    );
}

fn mod_updates_fake_dstjit(root: &Path) -> PathBuf {
    let path = root.join("mod-updates-fake-dstjit");
    let body = r#"if [ "$1" = "mod" ] && [ "$2" = "check-updates" ]; then
  echo "check" >> "$CHECK_LOG"
  state="$(cat "$UPDATES_STATE" 2>/dev/null || echo true)"
  if [ "$state" = "fail" ]; then
    echo "dstjit: Steam API 请求失败（exit=28: timeout）" >&2
    exit 3
  fi
  printf '{"mods":[{"id":"12345","installed_manifest":"111","latest_manifest":"222","latest_time_updated":200,"update_available":%s}],"checked_at":1}\n' "$state"
  exit 0
fi
if [ "$1" = "mod" ] && { [ "$2" = "update" ] || [ "$2" = "add" ]; }; then
  id="$3"
  echo "false" > "$UPDATES_STATE"
  printf '{"event":"start","id":"%s"}\n' "$id"
  printf '{"event":"done","id":"%s","files":1,"size_kb":1}\n' "$id"
  exit 0
fi
if [ "$1" = "mod" ] && [ "$2" = "list" ]; then
  printf '{"mods":[],"setup":[]}\n'
  exit 0
fi
exit 0
"#;
    write_executable(&path, body);
    path
}

fn check_count(path: &Path) -> usize {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

#[test]
fn mod_updates_endpoint_caches_refreshes_and_reports_cli_failures() {
    let fixture = Fixture::new("mod-updates-cache");
    let fake = mod_updates_fake_dstjit(&fixture.root);
    let check_log = fixture.root.join("check.log");
    let state = fixture.root.join("updates-state");
    fs::write(&state, "true").unwrap();
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("CHECK_LOG", check_log.to_str().unwrap()),
            ("UPDATES_STATE", state.to_str().unwrap()),
        ],
    );

    let path = format!("/api/saves/{CLUSTER}/mod-updates");
    let (status, body) = serve.http("GET", &path, None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["mods"][0]["id"], "12345");
    assert_eq!(value["mods"][0]["update_available"], true);
    assert_eq!(check_count(&check_log), 1);

    let (status, _) = serve.http("GET", &path, None);
    assert_eq!(status, 200);
    assert_eq!(check_count(&check_log), 1, "second call should hit cache");

    let (status, _) = serve.http("GET", &format!("{path}?refresh=1"), None);
    assert_eq!(status, 200);
    assert_eq!(check_count(&check_log), 2, "refresh=1 should re-run CLI");

    fs::write(&state, "fail").unwrap();
    let (status, body) = serve.http("GET", &format!("{path}?refresh=1"), None);
    assert_eq!(status, 500, "{body}");
    let value = json_body(&body);
    assert!(
        value["error"]
            .as_str()
            .is_some_and(|error| error.contains("Steam API 请求失败")),
        "{value}"
    );
}

#[test]
fn mod_updates_cache_is_invalidated_after_queue_update_success() {
    let fixture = Fixture::new("mod-updates-invalidate");
    let fake = mod_updates_fake_dstjit(&fixture.root);
    let check_log = fixture.root.join("check.log");
    let state = fixture.root.join("updates-state");
    fs::write(&state, "true").unwrap();
    let serve = Serve::spawn_env(
        &fixture.server(),
        &fixture.saves_root(),
        &[],
        &[
            ("DSTJIT_BIN", fake.to_str().unwrap()),
            ("CHECK_LOG", check_log.to_str().unwrap()),
            ("UPDATES_STATE", state.to_str().unwrap()),
        ],
    );

    let path = format!("/api/saves/{CLUSTER}/mod-updates");
    let (status, body) = serve.http("GET", &path, None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["mods"][0]["update_available"], true);
    assert_eq!(check_count(&check_log), 1);

    let (status, body) = serve.http(
        "POST",
        "/api/mods/queue",
        Some(r#"{"action":"update","ids":["12345"]}"#),
    );
    assert_eq!(status, 202, "{body}");
    wait_for_json(
        &serve,
        "/api/mods/queue",
        Duration::from_secs(10),
        |value| value["stats"]["done"].as_u64() == Some(1),
    );

    let (status, body) = serve.http("GET", &path, None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(check_count(&check_log), 2, "cache must be invalidated");
    assert_eq!(json_body(&body)["mods"][0]["update_available"], false);
}

#[test]
fn dev_file_api_spawns_cli_and_maps_errors() {
    let fixture = Fixture::new_bare("dev-files");
    fs::create_dir_all(fixture.saves_root()).unwrap();
    let project = fixture.server().join("dev_mods/demo_mod");
    fs::create_dir_all(project.join("scripts")).unwrap();
    fs::write(project.join("modinfo.lua"), "name = \"Demo\"\n").unwrap();
    fs::write(project.join("scripts/a.lua"), "return 1\n").unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    let (status, body) = serve.http("GET", "/api/dev/projects/demo_mod/files", None);
    assert_eq!(status, 200, "{body}");
    let files = json_body(&body)["files"].as_array().expect("files").clone();
    let paths: Vec<&str> = files
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["modinfo.lua", "scripts", "scripts/a.lua"]);

    let (status, body) = serve.http(
        "GET",
        "/api/dev/projects/demo_mod/file?path=modinfo.lua",
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["content"], "name = \"Demo\"\n");

    let (status, body) = serve.http(
        "PUT",
        "/api/dev/projects/demo_mod/file",
        Some(r#"{"path":"modinfo.lua","content":"name = \"Updated\"\n"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["ok"], true);
    assert_eq!(
        fs::read_to_string(project.join("modinfo.lua")).unwrap(),
        "name = \"Updated\"\n"
    );

    let (status, body) = serve.http(
        "PUT",
        "/api/dev/projects/demo_mod/file",
        Some(r#"{"path":"scripts/sub/new.lua","content":"return 2\n"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        fs::read_to_string(project.join("scripts/sub/new.lua")).unwrap(),
        "return 2\n"
    );

    for bad in ["../x", "/etc/passwd", "a/../../b"] {
        let encoded = bad.replace('/', "%2F");
        let (status, body) = serve.http(
            "GET",
            &format!("/api/dev/projects/demo_mod/file?path={encoded}"),
            None,
        );
        assert_eq!(status, 400, "bad path {bad}: {body}");
        let (status, body) = serve.http(
            "PUT",
            "/api/dev/projects/demo_mod/file",
            Some(&json!({"path": bad, "content": "x"}).to_string()),
        );
        assert_eq!(status, 400, "bad write path {bad}: {body}");
    }

    let (status, body) = serve.http(
        "GET",
        "/api/dev/projects/demo_mod/file?path=missing.lua",
        None,
    );
    assert_eq!(status, 404, "{body}");
    let (status, body) = serve.http("GET", "/api/dev/projects/missing_mod/files", None);
    assert_eq!(status, 404, "{body}");
}

#[test]
fn dev_update_api_spawns_cli_and_maps_errors() {
    let fixture = Fixture::new_bare("dev-update");
    fs::create_dir_all(fixture.saves_root()).unwrap();
    let project = fixture.server().join("dev_mods/demo_mod");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("modinfo.lua"),
        concat!(
            "-- keep comment\n",
            "name = \"Demo\"\n",
            "description = \"old\"\n",
            "author = \"Old\"\n",
            "version = \"0.1.0\"\n",
            "api_version = 10\n",
            "client_only_mod = false\n",
            "all_clients_require_mod = true\n",
            "configuration_options = { { name = \"mode\", default = 1 } }\n",
        ),
    )
    .unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    let (status, body) = serve.http(
        "PATCH",
        "/api/dev/projects/demo_mod",
        Some(
            r#"{"name":"Renamed","description":"new desc","author":"Alice","version":"1.2.3","type":"server_only"}"#,
        ),
    );
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["ok"], true, "{body}");
    assert_eq!(value["folder"], "demo_mod");
    assert_eq!(value["name"], "Renamed");
    assert_eq!(value["description"], "new desc");
    assert_eq!(value["author"], "Alice");
    assert_eq!(value["version"], "1.2.3");
    assert_eq!(value["client_only_mod"], false);
    assert_eq!(value["all_clients_require_mod"], false);

    let modinfo = fs::read_to_string(project.join("modinfo.lua")).unwrap();
    assert!(modinfo.contains("-- keep comment"), "{modinfo}");
    assert!(modinfo.contains("name = \"Renamed\""), "{modinfo}");
    assert!(modinfo.contains("description = \"new desc\""), "{modinfo}");
    assert!(modinfo.contains("author = \"Alice\""), "{modinfo}");
    assert!(modinfo.contains("version = \"1.2.3\""), "{modinfo}");
    assert!(modinfo.contains("client_only_mod = false"), "{modinfo}");
    assert!(modinfo.contains("all_clients_require_mod = false"), "{modinfo}");
    assert!(modinfo.contains("name = \"mode\""), "{modinfo}");

    let (status, body) = serve.http(
        "PATCH",
        "/api/dev/projects/missing_mod",
        Some(r#"{"name":"X"}"#),
    );
    assert_eq!(status, 404, "{body}");

    let (status, body) = serve.http(
        "PATCH",
        "/api/dev/projects/demo_mod",
        Some(r#"{"name":""}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("name"), "{body}");

    let long_name = "x".repeat(129);
    let (status, body) = serve.http(
        "PATCH",
        "/api/dev/projects/demo_mod",
        Some(&json!({"name": long_name}).to_string()),
    );
    assert_eq!(status, 400, "{body}");

    let (status, body) = serve.http(
        "PATCH",
        "/api/dev/projects/demo_mod",
        Some(r#"{"type":"bogus"}"#),
    );
    assert_eq!(status, 400, "{body}");
}

#[test]
fn dev_templates_api_lists_and_creates_with_templates() {
    let fixture = Fixture::new_bare("dev-templates");
    fs::create_dir_all(fixture.saves_root()).unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);

    let (status, body) = serve.http("GET", "/api/dev/templates", None);
    assert_eq!(status, 200, "{body}");
    let templates = json_body(&body)["templates"].as_array().expect("templates").clone();
    let ids: Vec<&str> = templates
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "blank",
            "prefab",
            "hook",
            "recipe",
            "worldgen",
            "ui",
            "server",
            "character",
            "component",
            "widget"
        ]
    );
    let component = templates
        .iter()
        .find(|item| item["id"] == "component")
        .unwrap();
    assert_eq!(component["addable"], true);

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(
            r#"{"folder":"prefab_mod","name":"Prefab Mod","type":"all_clients","template":"prefab","prefabName":"sword"}"#,
        ),
    );
    assert_eq!(status, 201, "{body}");
    let value = json_body(&body);
    assert_eq!(value["template"], "prefab", "{body}");
    assert!(
        value["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "scripts/prefabs/sword.lua"),
        "{body}"
    );
    let project = fixture.server().join("dev_mods/prefab_mod");
    assert!(project.join("scripts/prefabs/sword.lua").is_file());
    let modmain = fs::read_to_string(project.join("modmain.lua")).unwrap();
    assert!(modmain.contains("PrefabFiles"), "{modmain}");
    assert!(modmain.contains("\"sword\""), "{modmain}");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(r#"{"folder":"ui_mod","template":"ui","widgetName":"hud_widget"}"#),
    );
    assert_eq!(status, 201, "{body}");
    assert!(
        fixture
            .server()
            .join("dev_mods/ui_mod/scripts/widgets/hud_widget.lua")
            .is_file()
    );

    // 不传 template 保持旧行为（blank）。
    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(r#"{"folder":"legacy_mod","type":"all_clients"}"#),
    );
    assert_eq!(status, 201, "{body}");
    assert_eq!(json_body(&body)["template"], "blank");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(r#"{"folder":"bad_template","template":"component"}"#),
    );
    assert_eq!(status, 400, "{body}");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(r#"{"folder":"bad_name","template":"prefab","prefabName":"bad/name"}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(!fixture.server().join("dev_mods/bad_name").exists());

    // add template
    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/prefab_mod/templates",
        Some(r#"{"template":"component","name":"health"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["template"], "component");
    assert!(project.join("scripts/components/health.lua").is_file());

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/prefab_mod/templates",
        Some(r#"{"template":"component","name":"health"}"#),
    );
    assert_eq!(status, 409, "{body}");
    assert!(json_body(&body)["error"].as_str().unwrap().contains("已存在"));

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/prefab_mod/templates",
        Some(r#"{"template":"worldgen"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert!(project.join("modworldgenmain.lua").is_file());
    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/prefab_mod/templates",
        Some(r#"{"template":"worldgen"}"#),
    );
    assert_eq!(status, 409, "{body}");

    for template in ["recipe", "hook", "server"] {
        let body_json = json!({ "template": template }).to_string();
        let (status, body) =
            serve.http("POST", "/api/dev/projects/prefab_mod/templates", Some(&body_json));
        assert_eq!(status, 200, "{template}: {body}");
        let (status, body) =
            serve.http("POST", "/api/dev/projects/prefab_mod/templates", Some(&body_json));
        assert_eq!(status, 409, "{template}: {body}");
    }

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/missing_mod/templates",
        Some(r#"{"template":"prefab"}"#),
    );
    assert_eq!(status, 404, "{body}");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/prefab_mod/templates",
        Some(r#"{"template":"blank"}"#),
    );
    assert_eq!(status, 400, "{body}");
}

#[test]
fn dev_dirs_api_creates_empty_dirs_and_maps_errors() {
    let fixture = Fixture::new_bare("dev-dirs");
    fs::create_dir_all(fixture.saves_root()).unwrap();
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects",
        Some(r#"{"folder":"dir_mod","type":"all_clients"}"#),
    );
    assert_eq!(status, 201, "{body}");
    let project = fixture.server().join("dev_mods/dir_mod");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/dir_mod/dirs",
        Some(r#"{"path":"maps"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body), json!({"ok": true, "path": "maps"}));
    assert!(project.join("maps").is_dir());

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/dir_mod/dirs",
        Some(r#"{"path":"a/b"}"#),
    );
    assert_eq!(status, 200, "{body}");
    assert!(project.join("a/b").is_dir());

    let (status, body) = serve.http("GET", "/api/dev/projects/dir_mod/files", None);
    assert_eq!(status, 200, "{body}");
    let files = json_body(&body)["files"].as_array().unwrap().clone();
    let maps = files
        .iter()
        .find(|entry| entry["path"] == "maps")
        .expect("empty dir listed");
    assert_eq!(maps["type"], "dir", "{body}");
    assert!(files.iter().any(|entry| entry["path"] == "a/b"), "{body}");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/dir_mod/dirs",
        Some(r#"{"path":"maps"}"#),
    );
    assert_eq!(status, 409, "{body}");
    assert!(json_body(&body)["error"].as_str().unwrap().contains("已存在"));

    for bad in [
        r#"{"path":"../x"}"#,
        r#"{"path":"/etc/passwd"}"#,
        r#"{"path":"a//b"}"#,
        r#"{"path":"a b"}"#,
        r#"{"path":"中文"}"#,
        r#"{"path":""}"#,
        r#"{}"#,
        r#"{"path":123}"#,
    ] {
        let (status, body) = serve.http(
            "POST",
            "/api/dev/projects/dir_mod/dirs",
            Some(bad),
        );
        assert_eq!(status, 400, "bad body {bad}: {body}");
    }

    let long_path = "a".repeat(257);
    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/dir_mod/dirs",
        Some(&json!({"path": long_path}).to_string()),
    );
    assert_eq!(status, 400, "{body}");

    let (status, body) = serve.http(
        "POST",
        "/api/dev/projects/missing_mod/dirs",
        Some(r#"{"path":"maps"}"#),
    );
    assert_eq!(status, 404, "{body}");
}

#[test]
fn logs_structured_and_range_contract() {
    fn assert_no_active_steps(value: &Value) {
        fn walk(steps: &[Value]) {
            for step in steps {
                let status = step["status"].as_str().unwrap_or_default();
                assert!(
                    status != "running" && status != "pending",
                    "unexpected active step: {step}"
                );
                if let Some(children) = step["children"].as_array() {
                    walk(children);
                }
            }
        }
        for stage in value["stages"].as_array().unwrap() {
            walk(stage["steps"].as_array().unwrap());
        }
    }

    let fixture = Fixture::new_bare("logstruct");
    fixture.add_cluster(
        "Cluster_Logs",
        "[GAMEPLAY]\nmax_players = 6\n",
        &[("Master", true, "[SHARD]\nis_master = true\n")],
    );
    let serve = Serve::spawn(&fixture.server(), &fixture.saves_root(), &[]);
    let (status, body) = serve.http("POST", "/api/saves/Cluster_Logs/apply", Some("{}"));
    assert_eq!(status, 200, "{body}");
    let lib = fixture.server().join("bin64/lib64/dstjit");
    fs::create_dir_all(&lib).unwrap();
    let log_path = lib.join("DSTJIT_Cluster_Logs_Master.log");
    let log = "\
shard=Master vm=jit cluster=Cluster_Logs
1797443601.547 INFO boot: shim loaded
[00:00:00]: Starting Up
[00:00:01]: Registering Mods:
[00:00:01]: Mod: workshop-111 (Mod One) Loading modmain.lua
[00:00:02]: error calling Update in mod workshop-111 (Mod One): bad argument #1 to 'unpack' at 0x1111
LUA ERROR stack traceback:
    scripts/modmain.lua:12 in (main) (Lua) <1-20>
[00:00:03]: Disabling workshop-111 (Mod One) because it had an error.
[00:00:04]: weird unknown api-test line
[00:00:05]: Loading world: session/API/1
[00:00:06]: World generated on build 1 with save version: 5.27, using seed: 7
[00:00:07]: Shutting down
";
    fs::write(&log_path, log).unwrap();

    let (status, body) = serve.http("GET", "/api/logs/structured?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["cluster"], "Cluster_Logs");
    assert_eq!(value["shard"], "Master");
    assert!(value["path"]
        .as_str()
        .is_some_and(|path| path.ends_with("DSTJIT_Cluster_Logs_Master.log")));
    assert_eq!(value["file"]["parsed_lines"], 13, "{value}");
    assert_eq!(value["file"]["has_more"], false);
    assert_eq!(value["file"]["reset"], false);
    assert!(value["generated_at"].as_u64().unwrap() > 0);

    let stages = value["stages"].as_array().unwrap();
    let ids: Vec<&str> = stages.iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(
        ids,
        ["boot", "mods_index", "mods_load", "world_load", "worldgen", "runtime"]
    );
    // 服务未运行时，6 个阶段状态一律覆盖为 stopped（内容/错误聚合保持解析结果）。
    assert!(
        stages.iter().all(|item| item["status"] == "stopped"),
        "{value}"
    );
    assert_no_active_steps(&value);
    let mods_load = stages.iter().find(|s| s["id"] == "mods_load").unwrap();
    let mod_step = mods_load["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "mod:111")
        .expect("mod step");
    assert_eq!(mod_step["status"], "disabled");
    let errors = mod_step["errors"].as_array().unwrap();
    let unpack = errors
        .iter()
        .find(|e| e["message"].as_str().unwrap().contains("bad argument"))
        .expect("unpack error");
    assert_eq!(unpack["count"], 1);
    let disabling = errors
        .iter()
        .find(|e| e["message"].as_str().unwrap().contains("Disabling workshop-111"))
        .expect("disabling error");
    assert_eq!(disabling["count"], 1);

    let other = mods_load["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "other")
        .expect("other step");
    assert_eq!(other["count"], 1);
    assert_eq!(other["line_range"], json!([10, 10]));

    let runtime = stages.iter().find(|s| s["id"] == "runtime").unwrap();
    assert_eq!(runtime["status"], "stopped");

    // 重复请求不会重放；追加后只解析新增字节并聚合。
    let (status, body) = serve.http("GET", "/api/logs/structured?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["file"]["reset"], false);

    let appended = "\
[00:00:08]: error calling Update in mod workshop-111 (Mod One): bad argument #1 to 'unpack' at 0x2222
LUA ERROR stack traceback:
    scripts/modmain.lua:12 in (main) (Lua) <1-20>
[00:00:09]: Disabling workshop-111 (Mod One) because it had an error.
";
    {
        let mut file = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        file.write_all(appended.as_bytes()).unwrap();
    }
    let (status, body) = serve.http("GET", "/api/logs/structured?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    let value = json_body(&body);
    assert_eq!(value["file"]["parsed_lines"], 17, "{value}");
    assert_eq!(value["file"]["reset"], false);
    let mods_load = value["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "mods_load")
        .unwrap();
    let mod_step = mods_load["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "mod:111")
        .unwrap();
    let errors = mod_step["errors"].as_array().unwrap();
    let unpack = errors
        .iter()
        .find(|e| e["message"].as_str().unwrap().contains("bad argument"))
        .unwrap();
    assert_eq!(unpack["count"], 2);
    let disabling = errors
        .iter()
        .find(|e| e["message"].as_str().unwrap().contains("Disabling workshop-111"))
        .unwrap();
    assert_eq!(disabling["count"], 2);

    // /api/logs 尾行保持原语义（seek 改写后）。
    let (status, body) = serve.http("GET", "/api/logs?shard=Master&lines=2", None);
    assert_eq!(status, 200, "{body}");
    let logs = json_body(&body);
    assert_eq!(logs["lines"].as_array().unwrap().len(), 2);
    assert_eq!(
        logs["lines"][0],
        "    scripts/modmain.lua:12 in (main) (Lua) <1-20>"
    );
    assert!(logs["lines"][1]
        .as_str()
        .unwrap()
        .contains("Disabling workshop-111"));

    // /api/logs/range：1-based 行号片段与参数校验。
    let (status, body) =
        serve.http("GET", "/api/logs/range?shard=Master&start=4&count=2", None);
    assert_eq!(status, 200, "{body}");
    let range = json_body(&body);
    assert_eq!(range["start"], 4);
    assert_eq!(range["lines"][0], "[00:00:01]: Registering Mods:");
    assert!(range["lines"][1]
        .as_str()
        .unwrap()
        .contains("Mod: workshop-111"));

    let (status, body) =
        serve.http("GET", "/api/logs/range?shard=Master&start=999&count=5", None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(json_body(&body)["lines"], json!([]));

    for path in [
        "/api/logs/range?shard=Master",
        "/api/logs/range?shard=Master&start=0&count=2",
        "/api/logs/range?shard=Master&start=abc&count=2",
        "/api/logs/range?shard=Master&start=1&count=abc",
        "/api/logs/range?start=1&count=2",
        "/api/logs/structured",
    ] {
        let (status, body) = serve.http("GET", path, None);
        assert_eq!(status, 400, "{path}: {body}");
        assert!(json_body(&body)["error"].is_string(), "{body}");
    }

    let (status, body) =
        serve.http("GET", "/api/logs/range?shard=Master&start=1&count=5000", None);
    assert_eq!(status, 200, "{body}");
    assert!(json_body(&body)["lines"].as_array().unwrap().len() <= 1000);

    // 实例运行中按解析状态输出；停服后再次覆盖为 stopped。
    let (status, body) = serve.http(
        "POST",
        "/api/server/start",
        Some(r#"{"vm":"jit","shards":["Master"],"skip_sign":true}"#),
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("GET", "/api/logs/structured?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    let running = json_body(&body);
    let stages = running["stages"].as_array().unwrap();
    let boot = stages.iter().find(|item| item["id"] == "boot").unwrap();
    assert_eq!(boot["status"], "running", "{running}");
    assert!(
        stages
            .iter()
            .filter(|item| item["id"] != "boot")
            .all(|item| item["status"] == "pending"),
        "{running}"
    );

    let (status, body) = serve.http(
        "POST",
        "/api/server/stop",
        Some(r#"{"graceful":true,"timeout_s":2}"#),
    );
    assert_eq!(status, 200, "{body}");
    let (status, body) = serve.http("GET", "/api/logs/structured?shard=Master", None);
    assert_eq!(status, 200, "{body}");
    let stopped = json_body(&body);
    assert!(
        stopped["stages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["status"] == "stopped"),
        "{stopped}"
    );
}
