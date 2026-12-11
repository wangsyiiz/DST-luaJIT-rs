//! `dstjit run`：按 shard 前台起服、聚合日志、转发信号、建控制台 FIFO。

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::cluster::{self, Shard};
use crate::log::CliLog;
use crate::util::{CliError, ServerPaths, is_wrapper};

const DEFAULT_REF_JSON: &str =
    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json";
const DEFAULT_REF_SO: &str =
    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so";
const MAX_CHILDREN: usize = 64;

static CHILD_PIDS: [AtomicI32; MAX_CHILDREN] = [const { AtomicI32::new(0) }; MAX_CHILDREN];

pub struct RunOptions {
    pub dir: PathBuf,
    pub cluster: Option<String>,
    pub shard: Option<String>,
    pub vm: Option<String>,
    pub skip_sign: bool,
    pub no_console: bool,
    pub extra: Vec<String>,
}

struct Running {
    name: String,
    child: Child,
    pid_slot: usize,
    exit: Option<ExitStatus>,
}

struct ChannelGuard {
    paths: Vec<PathBuf>,
}

impl Drop for ChannelGuard {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn run(opts: RunOptions) -> Result<(), CliError> {
    let paths = ServerPaths::new(&opts.dir);
    if !paths.root.is_dir() {
        return Err(CliError::install(format!(
            "服务器目录不存在: {}",
            paths.root.display()
        )));
    }
    if !paths.entry.is_file() {
        return Err(CliError::install(format!(
            "找不到服务器入口: {}",
            paths.entry.display()
        )));
    }
    let cluster = cluster::resolve(&paths.root, opts.cluster.as_deref())?;
    let selected = cluster::select_shards(&cluster, opts.shard.as_deref())?;
    let selected: Vec<Shard> = selected.into_iter().cloned().collect();

    fs::create_dir_all(&paths.lib)
        .map_err(|e| CliError::install(format!("无法创建日志目录 {}: {e}", paths.lib.display())))?;
    let log = CliLog::open(&paths.lib)
        .map_err(|e| CliError::install(format!("无法创建日志目录 {}: {e}", paths.lib.display())))?;

    let real = if is_wrapper(&paths.entry) {
        let backup = paths.backup();
        if !backup.is_file() {
            return Err(CliError::install(format!(
                "入口是 wrapper 但真身缺失: {}",
                backup.display()
            )));
        }
        backup
    } else {
        paths.entry.clone()
    };

    let mut vm = opts
        .vm
        .clone()
        .or_else(|| configured_vm(&paths.lib))
        .unwrap_or_else(|| "jit".into());
    if vm != "jit" && vm != "puc" {
        return Err(CliError::usage(format!("--vm 只接受 jit|puc（实际 {vm}）")));
    }

    if !opts.skip_sign {
        match sign_and_check(&real, &paths.lib, &log) {
            Ok(()) => println!("step=sign ok"),
            Err(e) => {
                println!("WARN step=sign failed: {e}; 降级 puc");
                log.line("WARN", "sign", "RUN_SIGN_DEGRADE", &e);
                vm = "puc".into();
            }
        }
    } else {
        println!("step=sign skipped");
        log.line("INFO", "sign", "RUN_SIGN_SKIP", "skip-sign");
    }

    install_signal_handlers();
    let mut channels = ChannelGuard { paths: Vec::new() };
    let mut running: Vec<Running> = Vec::new();
    let mut readers = Vec::new();

    for (pid_slot, shard) in selected.iter().enumerate() {
        let shard_log = paths
            .lib
            .join(format!("DSTJIT_{}_{}.log", cluster.name, shard.name));
        let mut file = File::create(&shard_log).map_err(|e| {
            CliError::install(format!("创建日志 {} 失败: {e}", shard_log.display()))
        })?;
        let _ = writeln!(
            file,
            "shard={} vm={} cluster={}",
            shard.name, vm, cluster.name
        );

        let channel = if opts.no_console {
            None
        } else {
            let path = paths
                .lib
                .join(format!("console.{}.{}", cluster.name, shard.name));
            make_fifo(&path).map_err(|e| {
                CliError::install(format!("创建控制通道 {} 失败: {e}", path.display()))
            })?;
            channels.paths.push(path.clone());
            Some(path)
        };

        println!(
            "shard={} vm={} log={} channel={}",
            shard.name,
            vm,
            shard_log.display(),
            channel
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none".into())
        );

        let mut cmd = Command::new(&paths.entry);
        cmd.current_dir(&paths.bin64);
        cmd.arg("-shard").arg(&shard.name);
        if let Some(klei) = crate::util::home_klei_base()
            && let Some(conf_dir) = crate::util::conf_dir_for_cluster(&cluster.root, &klei)
        {
            cmd.arg("-conf_dir").arg(conf_dir);
        }
        cmd.arg("-cluster")
            .arg(&cluster.name)
            .args(&opts.extra)
            .env("DSTJIT_LUA_VM", &vm)
            .env("DSTJIT_LOG_PATH", &shard_log)
            .env("DSTJIT_CONFIG", paths.lib.join("dstjit.json"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if channel.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                for item in &mut running {
                    let _ = item.child.kill();
                }
                return Err(CliError::install(format!(
                    "启动 shard {} 失败（{}）: {e}",
                    shard.name,
                    paths.entry.display()
                )));
            }
        };
        let pid = child.id() as i32;
        if pid_slot < MAX_CHILDREN {
            CHILD_PIDS[pid_slot].store(pid, Ordering::SeqCst);
        }

        if let Some(stdout) = child.stdout.take() {
            readers.push(spawn_reader(
                stdout,
                shard_log.clone(),
                format!("{}/{}", cluster.name, shard.name),
            ));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(spawn_reader(
                stderr,
                shard_log.clone(),
                format!("{}/{}", cluster.name, shard.name),
            ));
        }
        if let (Some(channel), Some(stdin)) = (channel, child.stdin.take()) {
            spawn_console(channel, Arc::new(Mutex::new(stdin)));
        }
        running.push(Running {
            name: shard.name.clone(),
            child,
            pid_slot,
            exit: None,
        });
    }

    let mut first_bad: Option<i32> = None;
    loop {
        let mut all_done = true;
        let alive: Vec<i32> = running
            .iter()
            .filter(|item| item.exit.is_none())
            .map(|item| item.child.id() as i32)
            .collect();
        let mut terminate = false;
        for item in &mut running {
            if item.exit.is_some() {
                continue;
            }
            match item.child.try_wait() {
                Ok(Some(status)) => {
                    item.exit = Some(status);
                    if item.pid_slot < MAX_CHILDREN {
                        CHILD_PIDS[item.pid_slot].store(0, Ordering::SeqCst);
                    }
                    let code = status_code(status);
                    if code != 0 {
                        if first_bad.is_none() {
                            first_bad = Some(code);
                        }
                        terminate = true;
                    }
                }
                Ok(None) => all_done = false,
                Err(e) => {
                    println!("ERROR shard={} wait failed: {e}", item.name);
                    log.line(
                        "ERROR",
                        "run",
                        "RUN_WAIT",
                        &format!("shard={} {e}", item.name),
                    );
                    item.exit = Some(fake_status(1));
                    first_bad.get_or_insert(1);
                }
            }
        }
        if terminate {
            for pid in &alive {
                unsafe {
                    libc::kill(*pid, libc::SIGTERM);
                }
            }
        }
        if all_done {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }

    log.line(
        "INFO",
        "run",
        "RUN_DONE",
        &format!("shards={} first_bad={first_bad:?}", selected.len()),
    );
    // 等 stdout/stderr 读线程把最后几行落盘，保证 run 返回后日志完整。
    for reader in readers {
        let _ = reader.join();
    }
    match first_bad {
        Some(code) if code != 0 => Err(CliError::new(code.clamp(1, 255) as u8, "")),
        _ => Ok(()),
    }
}

fn status_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        code
    } else if let Some(signal) = status.signal() {
        128 + signal
    } else {
        1
    }
}

fn fake_status(code: i32) -> ExitStatus {
    ExitStatus::from_raw(code << 8)
}

pub(crate) fn configured_vm(lib: &Path) -> Option<String> {
    let text = fs::read_to_string(lib.join("dstjit.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = value
        .get("lua_vm_type")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("LuaVmType").and_then(|v| v.as_str()))?;
    match dstjit_common::GameLuaType::parse(raw) {
        Some(dstjit_common::GameLuaType::Game) => Some("puc".into()),
        Some(dstjit_common::GameLuaType::Jit) => Some("jit".into()),
        None => None,
    }
}

pub(crate) fn sign_and_check(real: &Path, lib: &Path, log: &CliLog) -> Result<(), String> {
    let ref_json = std::env::var_os("DSTJIT_REF_JSON")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_REF_JSON));
    let ref_so = std::env::var_os("DSTJIT_REF_SO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_REF_SO));
    let clues = std::env::var_os("DSTJIT_CLUES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("clues_server.json"));
    for (label, path) in [
        ("ref_json", &ref_json),
        ("ref_so", &ref_so),
        ("clues", &clues),
    ] {
        if !path.is_file() {
            return Err(format!("{label} 缺失: {}", path.display()));
        }
    }

    let staging = lib.join("signatures_server.json.staging");
    let result = (|| -> Result<(), String> {
        let analysis = dstjit_sig::engine::sign(
            real,
            &ref_json,
            &ref_so,
            &clues,
            dstjit_sig::engine::EngineOptions {
                accept_size_equal_c2: true,
            },
        )
        .map_err(|e| e.to_string())?;
        let mut signature = serde_json::to_value(&analysis.signature).map_err(|e| e.to_string())?;
        if let Some(obj) = signature.as_object_mut() {
            obj.entry("hotfixes")
                .or_insert_with(|| serde_json::json!({}));
        }
        fs::write(
            &staging,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&signature).map_err(|e| e.to_string())?
            ),
        )
        .map_err(|e| e.to_string())?;
        let db = dstjit_sig::SignatureDb::load_frozen(&staging).map_err(|e| e.to_string())?;
        let located = dstjit_sig::locate_io_hijack(real, &db).map_err(|e| e.to_string())?;
        dstjit_sig::merge_hotfixes_into_db(&staging, &located).map_err(|e| e.to_string())?;
        let report = dstjit_sig::verify_binary(real, &staging).map_err(|e| e.to_string())?;
        log.line("INFO", "sign", "RUN_SIGN", &report.summary());
        if !report.ok() {
            return Err(report.errors.join("; "));
        }
        let target = lib.join("signatures_server.json");
        let prev = lib.join("signatures_server.json.prev");
        if target.is_file() {
            let _ = fs::remove_file(&prev);
            fs::rename(&target, &prev).map_err(|e| e.to_string())?;
        }
        fs::rename(&staging, &target).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

fn make_fifo(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        fs::remove_file(path)?;
    }
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other("path contains NUL"))?;
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(crate) fn spawn_reader<R: std::io::Read + Send + 'static>(
    reader: R,
    log_path: PathBuf,
    label: String,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut file = OpenOptions::new().append(true).open(&log_path).ok();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let text = line.trim_end_matches(['\r', '\n']);
                    if let Some(file) = &mut file {
                        let _ = writeln!(file, "{text}");
                        let _ = file.flush();
                    }
                    println!("[{label}] {text}");
                }
                Err(_) => break,
            }
        }
    })
}

fn spawn_console(path: PathBuf, stdin: Arc<Mutex<ChildStdin>>) {
    thread::spawn(move || {
        let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
            return;
        };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => thread::sleep(Duration::from_millis(20)),
                Ok(_) => {
                    if let Ok(mut stdin) = stdin.lock() {
                        let _ = stdin.write_all(line.as_bytes());
                        let _ = stdin.flush();
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(
            libc::SIGINT,
            forward_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            forward_signal as *const () as libc::sighandler_t,
        );
    }
}

extern "C" fn forward_signal(signal: libc::c_int) {
    for slot in &CHILD_PIDS {
        let pid = slot.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe {
                libc::kill(pid, signal);
            }
        }
    }
}

/// cmd 侧复用：读取日志新增内容。
pub fn read_new_lines(path: &Path, offset: &mut u64) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let len = bytes.len() as u64;
    if len <= *offset {
        return Vec::new();
    }
    let start = (*offset as usize).min(bytes.len());
    *offset = len;
    String::from_utf8_lossy(&bytes[start..])
        .lines()
        .map(ToString::to_string)
        .collect()
}
