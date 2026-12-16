//! `dstjit run`：按 shard 前台起服、聚合日志、转发信号、建控制台 FIFO。

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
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
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

pub struct RunOptions {
    pub dir: PathBuf,
    pub cluster: Option<String>,
    pub shard: Option<String>,
    pub vm: Option<String>,
    pub skip_sign: bool,
    pub no_console: bool,
    /// 机器可读事件：stdout 每行一个 JSON（供 `serve` 解析）。
    pub json_events: bool,
    pub extra: Vec<String>,
}

pub struct SpawnShardOptions<'a> {
    /// 实际执行的入口（wrapper 或真身）。
    pub entry: &'a Path,
    pub bin64: &'a Path,
    pub lib_dir: &'a Path,
    pub cluster_name: &'a str,
    pub cluster_root: &'a Path,
    pub shard: &'a str,
    pub extra_args: &'a [String],
    pub vm: &'a str,
    pub config_path: &'a Path,
    /// 是否建控制台 FIFO 并转发到子进程 stdin。
    pub console: bool,
    /// `Some(true)` 注入 `DSTJIT_TICK_PROBE=1`；`Some(false)` 移除该变量；
    /// `None` 保持调用方环境不变。
    pub tick_probe: Option<bool>,
    /// 日志第一行（由调用方决定是否带 source=serve）。
    pub log_header: &'a str,
    /// 是否把子进程输出镜像到当前 stdout（`--json-events` 时必须关闭）。
    pub mirror_stdout: bool,
}

pub struct SpawnedShard {
    pub child: Child,
    pub pid: u32,
    pub log_path: PathBuf,
    pub channel: Option<PathBuf>,
    pub channel_owned: bool,
    pub channel_inode: Option<u64>,
    pub channel_owner: Option<PathBuf>,
    pub console_stop: Option<Arc<AtomicBool>>,
    pub console_thread: Option<thread::JoinHandle<()>>,
    pub readers: Vec<thread::JoinHandle<()>>,
}

struct Running {
    name: String,
    child: Child,
    pid_slot: usize,
    exit: Option<ExitStatus>,
    console_stop: Option<Arc<AtomicBool>>,
    console_thread: Option<thread::JoinHandle<()>>,
}

struct ChannelGuard {
    channels: Vec<(PathBuf, Option<u64>, PathBuf)>,
}

impl Drop for ChannelGuard {
    fn drop(&mut self) {
        for (channel, inode, owner) in &self.channels {
            remove_owned_channel(channel, *inode, owner);
        }
    }
}

pub fn run(opts: RunOptions) -> Result<(), CliError> {
    let json_events = opts.json_events;
    STOP_REQUESTED.store(false, Ordering::SeqCst);
    let info = |text: String| {
        if json_events {
            eprintln!("{text}");
        } else {
            println!("{text}");
        }
    };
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

    let skip_sign = opts.skip_sign
        || env_flag_truthy(std::env::var_os("DSTJIT_SKIP_SIGN").as_deref());
    if !skip_sign {
        match sign_and_check(&real, &paths.lib, &log) {
            Ok(()) => info("step=sign ok".into()),
            Err(e) => {
                info(format!("WARN step=sign failed: {e}; 降级 puc"));
                log.line("WARN", "sign", "RUN_SIGN_DEGRADE", &e);
                vm = "puc".into();
            }
        }
    } else {
        info("step=sign skipped".into());
        log.line("INFO", "sign", "RUN_SIGN_SKIP", "skip-sign");
    }

    install_signal_handlers();
    let mut channels = ChannelGuard {
        channels: Vec::new(),
    };
    let mut running: Vec<Running> = Vec::new();
    let mut readers = Vec::new();

    for (pid_slot, shard) in selected.iter().enumerate() {
        let header = format!("shard={} vm={} cluster={}", shard.name, vm, cluster.name);
        let spawned = spawn_shard(SpawnShardOptions {
            entry: &paths.entry,
            bin64: &paths.bin64,
            lib_dir: &paths.lib,
            cluster_name: &cluster.name,
            cluster_root: &cluster.root,
            shard: &shard.name,
            extra_args: &opts.extra,
            vm: &vm,
            config_path: &paths.lib.join("dstjit.json"),
            console: !opts.no_console,
            tick_probe: None,
            log_header: &header,
            mirror_stdout: !json_events,
        })
        .map_err(|e| {
            for item in &mut running {
                let _ = item.child.kill();
            }
            stop_consoles(&mut running);
            CliError::install(format!(
                "启动 shard {} 失败（{}）: {e}",
                shard.name,
                paths.entry.display()
            ))
        })?;
        let shard_log = spawned.log_path.clone();
        if spawned.channel_owned
            && let (Some(channel), Some(owner)) = (&spawned.channel, &spawned.channel_owner)
        {
            channels
                .channels
                .push((channel.clone(), spawned.channel_inode, owner.clone()));
        }
        emit_event(
            json_events,
            serde_json::json!({
                "event": "shard_started",
                "shard": shard.name,
                "pid": spawned.pid,
                "vm": vm,
            }),
        );
        info(format!(
            "shard={} vm={} log={} channel={}",
            shard.name,
            vm,
            shard_log.display(),
            spawned
                .channel
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "none".into())
        ));
        let pid = spawned.pid as i32;
        if pid_slot < MAX_CHILDREN {
            CHILD_PIDS[pid_slot].store(pid, Ordering::SeqCst);
        }
        readers.extend(spawned.readers);
        running.push(Running {
            name: shard.name.clone(),
            child: spawned.child,
            pid_slot,
            exit: None,
            console_stop: spawned.console_stop,
            console_thread: spawned.console_thread,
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
                    emit_event(
                        json_events,
                        serde_json::json!({
                            "event": "shard_exited",
                            "shard": item.name,
                            "code": status.code(),
                            "signal": status.signal(),
                        }),
                    );
                    let clean_stop = STOP_REQUESTED.load(Ordering::SeqCst)
                        && matches!(status.signal(), Some(libc::SIGTERM) | Some(libc::SIGINT));
                    if code != 0 && !clean_stop {
                        if first_bad.is_none() {
                            first_bad = Some(code);
                        }
                        terminate = true;
                    }
                }
                Ok(None) => all_done = false,
                Err(e) => {
                    info(format!("ERROR shard={} wait failed: {e}", item.name));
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
    stop_consoles(&mut running);
    let exit_code = match first_bad {
        Some(code) if code != 0 => code.clamp(1, 255),
        _ => 0,
    };
    emit_event(
        json_events,
        serde_json::json!({ "event": "run_exit", "code": exit_code }),
    );
    if exit_code != 0 {
        Err(CliError::new(exit_code as u8, ""))
    } else {
        Ok(())
    }
}

/// `--json-events` 模式下每行一个 JSON；普通模式下不输出。
fn emit_event(enabled: bool, value: serde_json::Value) {
    if !enabled {
        return;
    }
    println!("{value}");
    let _ = std::io::stdout().flush();
}

fn stop_consoles(running: &mut [Running]) {
    for item in running.iter_mut() {
        if let Some(stop) = item.console_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
    for item in running.iter_mut() {
        if let Some(handle) = item.console_thread.take() {
            let _ = handle.join();
        }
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
        .unwrap_or_else(|| {
            let home_ref = crate::release::dstjit_home()
                .ok()
                .map(|home| home.join(crate::release::LUA51REF_NAME));
            [
                Some(lib.join(crate::release::LUA51REF_NAME)),
                home_ref,
                Some(PathBuf::from(DEFAULT_REF_SO)),
            ]
            .into_iter()
            .flatten()
            .find(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from(DEFAULT_REF_SO))
        });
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
    let target = lib.join("signatures_server.json");
    let baseline = target.is_file().then_some(target.as_path());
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
        if let Some(baseline) = baseline {
            dstjit_sig::merge_engine_entries_from_baseline(&staging, baseline)
                .map_err(|e| e.to_string())?;
        }
        let report = dstjit_sig::verify_binary(real, &staging).map_err(|e| e.to_string())?;
        log.line("INFO", "sign", "RUN_SIGN", &report.summary());
        if !report.ok() {
            return Err(report.errors.join("; "));
        }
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

/// 拉起一个 shard 的唯一实现：cwd / conf_dir / 环境变量 / 日志 / FIFO / 转发。
pub fn spawn_shard(opts: SpawnShardOptions<'_>) -> std::io::Result<SpawnedShard> {
    let log_path = opts
        .lib_dir
        .join(format!("DSTJIT_{}_{}.log", opts.cluster_name, opts.shard));
    let mut log = File::create(&log_path)?;
    writeln!(log, "{}", opts.log_header)?;

    let channel = if opts.console {
        Some(
            opts.lib_dir
                .join(format!("console.{}.{}", opts.cluster_name, opts.shard)),
        )
    } else {
        None
    };
    let (channel_owned, channel_inode, channel_owner) = if let Some(channel) = &channel {
        let (inode, owner) = claim_channel(channel)?;
        (true, inode, Some(owner))
    } else {
        (false, None, None)
    };

    let mut cmd = Command::new(opts.entry);
    cmd.current_dir(opts.bin64);
    cmd.arg("-shard").arg(opts.shard);
    if let Some(klei) = crate::util::home_klei_base()
        && let Some(conf_dir) = crate::util::conf_dir_for_cluster(opts.cluster_root, &klei)
    {
        cmd.arg("-conf_dir").arg(conf_dir);
    }
    cmd.arg("-cluster")
        .arg(opts.cluster_name)
        .args(opts.extra_args)
        .env("DSTJIT_LUA_VM", opts.vm)
        .env("DSTJIT_LOG_PATH", &log_path)
        .env("DSTJIT_CONFIG", opts.config_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match opts.tick_probe {
        Some(true) => {
            cmd.env("DSTJIT_TICK_PROBE", "1");
        }
        Some(false) => {
            cmd.env_remove("DSTJIT_TICK_PROBE");
        }
        None => {}
    }
    if channel.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            if channel_owned && let (Some(channel), Some(owner)) = (&channel, &channel_owner) {
                remove_owned_channel(channel, channel_inode, owner);
            }
            return Err(err);
        }
    };
    let pid = child.id();
    let label = format!("{}/{}", opts.cluster_name, opts.shard);
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        readers.push(spawn_reader(
            stdout,
            log_path.clone(),
            label.clone(),
            opts.mirror_stdout,
        ));
    }
    if let Some(stderr) = child.stderr.take() {
        readers.push(spawn_reader(
            stderr,
            log_path.clone(),
            label,
            opts.mirror_stdout,
        ));
    }
    let (console_stop, console_thread) =
        if let (Some(channel), Some(stdin)) = (channel.clone(), child.stdin.take()) {
            let stop = Arc::new(AtomicBool::new(false));
            let relay = spawn_console_relay(channel, Arc::new(Mutex::new(stdin)), stop.clone());
            (Some(stop), Some(relay))
        } else {
            (None, None)
        };
    Ok(SpawnedShard {
        child,
        pid,
        log_path,
        channel,
        channel_owned,
        channel_inode,
        channel_owner,
        console_stop,
        console_thread,
        readers,
    })
}

fn owner_path(channel: &Path) -> PathBuf {
    let mut name = channel.as_os_str().to_os_string();
    name.push(".owner");
    PathBuf::from(name)
}

fn read_owner_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn write_owner(path: &Path) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    write!(file, "{}", std::process::id())
}

/// 占用 FIFO 所有权。返回 (inode, owner 文件路径)。
fn claim_channel(channel: &Path) -> std::io::Result<(Option<u64>, PathBuf)> {
    let owner = owner_path(channel);
    let in_use = || {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "console channel {} is in use by another live serve; refusing to overwrite",
                channel.display()
            ),
        )
    };
    if channel.exists() {
        match read_owner_pid(&owner) {
            Some(pid) if pid != std::process::id() && pid_alive(pid) => {
                return Err(in_use());
            }
            Some(_) => {
                // 自己或已退出实例留下的 FIFO，可安全清理。
                let _ = fs::remove_file(channel);
                let _ = fs::remove_file(&owner);
            }
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "console channel {} exists without owner; refusing to overwrite",
                        channel.display()
                    ),
                ));
            }
        }
    }
    match write_owner(&owner) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            match read_owner_pid(&owner) {
                Some(pid) if pid != std::process::id() && pid_alive(pid) => {
                    return Err(in_use());
                }
                _ => {
                    let _ = fs::remove_file(&owner);
                    write_owner(&owner)?;
                }
            }
        }
        Err(err) => return Err(err),
    }
    if channel.exists() {
        let _ = fs::remove_file(&owner);
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "console channel {} appeared during startup; refusing to overwrite",
                channel.display()
            ),
        ));
    }
    if let Err(err) = make_fifo(channel) {
        let _ = fs::remove_file(&owner);
        return Err(err);
    }
    let inode = fs::symlink_metadata(channel).ok().map(|meta| meta.ino());
    Ok((inode, owner))
}

pub(crate) fn remove_owned_channel(channel: &Path, inode: Option<u64>, owner: &Path) {
    if let Ok(meta) = fs::symlink_metadata(channel)
        && inode.is_none_or(|expected| meta.ino() == expected)
    {
        let _ = fs::remove_file(channel);
    }
    if read_owner_pid(owner) == Some(std::process::id()) {
        let _ = fs::remove_file(owner);
    }
}

pub(crate) fn make_fifo(path: &Path) -> std::io::Result<()> {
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
    mirror: bool,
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
                    if mirror {
                        println!("[{label}] {text}");
                    }
                }
                Err(_) => break,
            }
        }
    })
}

/// 控制台 FIFO → 子进程 stdin 的转发线程；`stop` 置位后线程尽快退出。
pub(crate) fn spawn_console_relay(
    path: PathBuf,
    stdin: Arc<Mutex<ChildStdin>>,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let Ok(mut file) = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
        else {
            return;
        };
        let mut pending = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match file.read(&mut buffer) {
                Ok(0) => thread::sleep(Duration::from_millis(20)),
                Ok(count) => {
                    pending.extend_from_slice(&buffer[..count]);
                    while let Some(position) = pending.iter().position(|byte| *byte == b'\n') {
                        let line: Vec<u8> = pending.drain(..=position).collect();
                        if let Ok(mut stdin) = stdin.lock() {
                            if stdin.write_all(&line).is_err() {
                                return;
                            }
                            let _ = stdin.flush();
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    })
}

/// 受控子进程停止的唯一实现：graceful=SIGTERM→超时 SIGKILL；否则直接 SIGKILL。
pub fn stop_children(
    children: &mut [&mut Child],
    graceful: bool,
    timeout: Duration,
) -> Vec<Option<ExitStatus>> {
    let mut statuses: Vec<Option<ExitStatus>> = vec![None; children.len()];
    if graceful {
        for child in children.iter() {
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
            }
        }
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let mut alive = false;
            for (index, child) in children.iter_mut().enumerate() {
                if statuses[index].is_some() {
                    continue;
                }
                match child.try_wait() {
                    Ok(Some(status)) => statuses[index] = Some(status),
                    Ok(None) => alive = true,
                    Err(_) => {
                        let _ = child.kill();
                        if let Ok(status) = child.wait() {
                            statuses[index] = Some(status);
                        }
                    }
                }
            }
            if !alive || std::time::Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        for (index, child) in children.iter_mut().enumerate() {
            if statuses[index].is_none() {
                let _ = child.kill();
            }
        }
    } else {
        for child in children.iter_mut() {
            let _ = child.kill();
        }
    }
    for (index, child) in children.iter_mut().enumerate() {
        if statuses[index].is_none()
            && let Ok(status) = child.wait()
        {
            statuses[index] = Some(status);
        }
    }
    statuses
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
    STOP_REQUESTED.store(true, Ordering::SeqCst);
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

/// 环境变量开关：空值、`0`、`false`（忽略大小写与首尾空白）为假，其余非空值为真。
fn env_flag_truthy(value: Option<&std::ffi::OsStr>) -> bool {
    let Some(value) = value.and_then(|raw| raw.to_str()) else {
        return false;
    };
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !trimmed.eq_ignore_ascii_case("0")
        && !trimmed.eq_ignore_ascii_case("false")
}

#[cfg(test)]
mod tests {
    use super::env_flag_truthy;
    use std::ffi::OsStr;

    #[test]
    fn env_flag_truthy_parsing() {
        assert!(!env_flag_truthy(None));
        assert!(!env_flag_truthy(Some(OsStr::new(""))));
        assert!(!env_flag_truthy(Some(OsStr::new("   "))));
        assert!(!env_flag_truthy(Some(OsStr::new("0"))));
        assert!(!env_flag_truthy(Some(OsStr::new("false"))));
        assert!(!env_flag_truthy(Some(OsStr::new("  FALSE "))));
        assert!(env_flag_truthy(Some(OsStr::new("1"))));
        assert!(env_flag_truthy(Some(OsStr::new("true"))));
        assert!(env_flag_truthy(Some(OsStr::new("  TRUE "))));
        assert!(env_flag_truthy(Some(OsStr::new("yes"))));
    }
}
