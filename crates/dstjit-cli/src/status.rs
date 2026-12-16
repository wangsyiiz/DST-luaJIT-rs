//! `dstjit status`：只读日志/配置/签名/哨兵，输出固定六行与总判定。

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::util::{CliError, ServerPaths, build_id_sha16, is_wrapper, sha256_file};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Fail,
    Unknown,
    Stale,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Fail => "FAIL",
            Self::Unknown => "UNKNOWN",
            Self::Stale => "STALE",
        }
    }

    fn is_bad(self) -> bool {
        self == Self::Fail
    }

    fn is_not_ok(self) -> bool {
        self != Self::Ok
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub struct StatusOptions {
    pub dir: PathBuf,
    pub json: bool,
}

pub struct StatusReport {
    boot: Level,
    hook: Level,
    inject: Level,
    config: Level,
    verify: Level,
    vm_world: Level,
    vm: String,
    world: String,
    sentinel: bool,
    result: String,
    overall: String,
    first: Option<&'static str>,
    evidence: [String; 6],
}

/// 安装态：只描述 `dstjit install` 的产物是否在位。
///
/// wrapper / 真身判断沿用本文件既有的 [`is_wrapper`] / [`real_binary`]，
/// 签名判断沿用 [`judge_verify`]，不再另写一套。
struct InstallState {
    installed: bool,
    wrapper: bool,
    real_elf: bool,
    injector: bool,
    host: bool,
    luajit: bool,
    signatures: bool,
    config: bool,
    binary_sha256: Option<String>,
    build_id: Option<String>,
}

pub fn run(opts: StatusOptions) -> Result<(), CliError> {
    let paths = ServerPaths::new(&opts.dir);
    if !paths.root.exists() {
        return Err(CliError::install(format!(
            "目录不存在: {}",
            paths.root.display()
        )));
    }
    if paths.lib.is_dir() && std::fs::read_dir(&paths.lib).is_err() {
        return Err(CliError::install(format!(
            "日志目录不可读: {}",
            paths.lib.display()
        )));
    }
    let logs = load_logs(&paths.lib);
    let joined = logs.join("\n");
    let config_path = paths.lib.join("dstjit.json");
    let real = real_binary(&paths);
    let signature = paths.lib.join("signatures_server.json");

    let boot = judge_boot(&joined);
    let hook = judge_hook(&joined);
    let inject = judge_inject(&joined);
    let config = judge_config(&config_path, &joined);
    let verify = judge_verify(&signature, real.as_deref(), &joined);
    let sentinel = sentinel_present(&paths, &config_path);
    let stale = marker_stale(&paths, real.as_deref());
    let (vm, world) = read_vm_world(&joined, sentinel, stale);
    let vm_world = judge_vm_world(&vm, &world, sentinel, stale);

    let mut report = StatusReport {
        boot,
        hook,
        inject,
        config,
        verify,
        vm_world,
        vm: vm.clone(),
        world: world.clone(),
        sentinel,
        result: String::new(),
        overall: String::new(),
        first: None,
        evidence: [
            evidence_boot(&joined),
            evidence_hook(&joined),
            evidence_inject(&joined),
            evidence_config(&config_path, &joined),
            evidence_verify(&signature, real.as_deref(), &joined),
            format!(
                "VM={vm} world={world} sentinel={}",
                if sentinel { "present" } else { "clear" }
            ),
        ],
    };
    let lines = [
        ("boot", report.boot),
        ("hook", report.hook),
        ("inject", report.inject),
        ("config", report.config),
        ("verify", report.verify),
        ("vm/world", report.vm_world),
    ];
    report.first = lines
        .iter()
        .find(|(_, level)| level.is_not_ok())
        .map(|(name, _)| *name);

    let any_fail = lines.iter().any(|(_, level)| level.is_bad());
    if any_fail {
        report.overall = "FAILED".into();
    } else if lines.iter().any(|(_, level)| level.is_not_ok())
        || vm != "jit"
        || world != "generated"
        || sentinel
    {
        report.overall = "DEGRADED".into();
    } else {
        report.overall = "OK".into();
    }
    report.result = if sentinel {
        "运行中".into()
    } else if report.overall == "OK" {
        "接入成功".into()
    } else {
        "未成功".into()
    };

    if opts.json {
        let first = report.first.unwrap_or("n/a");
        let install = install_state(&paths, &report);
        let value = json!({
            "dir": paths.root.display().to_string(),
            "installed": install.installed,
            "wrapper": install.wrapper,
            "real_elf": install.real_elf,
            "libs": {
                "injector": install.injector,
                "host": install.host,
                "luajit": install.luajit,
            },
            "signatures": install.signatures,
            "config": install.config,
            "binary_sha256": install.binary_sha256,
            "build_id": install.build_id,
            "boot": report.boot.as_str(),
            "hook": report.hook.as_str(),
            "inject": report.inject.as_str(),
            "config_level": report.config.as_str(),
            "verify": report.verify.as_str(),
            "vm": report.vm,
            "world": report.world,
            "sentinel": if report.sentinel { "present" } else { "clear" },
            "result": report.result,
            "status": report.overall,
            "first": first,
            "evidence": report.evidence,
        });
        let text = serde_json::to_string_pretty(&value)
            .map_err(|e| CliError::install(format!("序列化 status JSON 失败: {e}")))?;
        println!("{text}");
        return Ok(());
    }

    print_line("boot", report.boot, &report.evidence[0]);
    print_line("hook", report.hook, &report.evidence[1]);
    print_line("inject", report.inject, &report.evidence[2]);
    print_line("config", report.config, &report.evidence[3]);
    print_line("verify", report.verify, &report.evidence[4]);
    let first = report.first.unwrap_or("n/a");
    println!(
        "{:<8} {}  {} result={} first={}",
        "vm/world", report.vm_world, report.evidence[5], report.result, first
    );
    println!("status: {}", report.overall);
    Ok(())
}

fn install_state(paths: &ServerPaths, report: &StatusReport) -> InstallState {
    let wrapper = is_wrapper(&paths.entry);
    let real = real_binary(paths);
    let real_elf = real.as_deref().is_some_and(Path::is_file);
    let injector = ["libInjector.so", "libdstjit_shim.so"]
        .iter()
        .any(|name| paths.lib.join(name).is_file());
    let host = paths.lib.join("libdstjit_host.so").is_file();
    let luajit = luajit_lib_present(&paths.lib);
    let binary_sha256 = real.as_deref().and_then(|path| sha256_file(path).ok());
    let build_id = binary_sha256.as_deref().map(|hash| hash[..16].to_string());
    InstallState {
        installed: wrapper && injector && host && luajit,
        wrapper,
        real_elf,
        injector,
        host,
        luajit,
        signatures: report.verify == Level::Ok,
        config: report.config == Level::Ok,
        binary_sha256,
        build_id,
    }
}

/// `install` 把 libluajit 原样拷贝成发布目录里的文件名（可能是
/// `libluajit.so` 或 `libluajit-5.1.so.2`），这里按前缀 + `.so` 认定在位。
fn luajit_lib_present(lib: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(lib) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if !path.is_file() {
            return false;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        name.starts_with("libluajit") && name.contains(".so")
    })
}

fn print_line(name: &str, level: Level, evidence: &str) {
    println!("{name:<8} {level}  evidence={evidence}");
}

fn load_logs(lib: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let host = lib.join("dstjit-host.log");
    if host.is_file() {
        files.push(host);
    }
    if let Ok(entries) = std::fs::read_dir(lib) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("DSTJIT_") && name.ends_with(".log") && path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    files.dedup();
    files
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect()
}

fn judge_boot(log: &str) -> Level {
    if log.contains("boot: shim loaded") || (log.contains("boot:") && !log.contains("boot: failed"))
    {
        Level::Ok
    } else if log.contains("dlerror") || log.contains("boot: failed") {
        Level::Fail
    } else {
        Level::Unknown
    }
}

fn judge_hook(log: &str) -> Level {
    if log.contains("hook: chdir install failed") || log.contains("hook: chdir not found") {
        Level::Fail
    } else if log.contains("installed injector startup hook")
        || log.contains("hook: chdir installed")
    {
        Level::Ok
    } else {
        Level::Unknown
    }
}

fn judge_inject(log: &str) -> Level {
    if log.contains("Inject failed")
        || log.contains("inject: failed")
        || log.contains("crash: previous run did not exit cleanly")
        || log.contains("inject: skipped")
    {
        Level::Fail
    } else if log.contains("Inject start") || log.contains("inject: triggered by ../data") {
        Level::Ok
    } else {
        Level::Unknown
    }
}

fn judge_config(path: &Path, log: &str) -> Level {
    if log.contains("ERROR config:") || log.contains("ERROR config ") {
        return Level::Fail;
    }
    match std::fs::read_to_string(path) {
        Ok(text) => match dstjit_common::Config::from_json_str(&text) {
            Ok(_) => Level::Ok,
            Err(_) => Level::Fail,
        },
        Err(_) if log.contains("config:") => Level::Ok,
        Err(_) => Level::Unknown,
    }
}

fn judge_verify(signature: &Path, real: Option<&Path>, log: &str) -> Level {
    if let Ok(sig) = dstjit_sig::SignatureDb::load_frozen(signature)
        && let Some(real) = real
        && let Ok(bin) = build_id_sha16(real)
    {
        return if sig.build_id.sha16 == bin {
            Level::Ok
        } else {
            Level::Fail
        };
    }
    if let Some(line) = log.lines().rev().find(|l| l.contains("verify: build_id=")) {
        if line.contains("check=ok") {
            Level::Ok
        } else if line.contains("check=FAILED") {
            Level::Fail
        } else {
            Level::Unknown
        }
    } else {
        Level::Unknown
    }
}

fn read_vm_world(log: &str, sentinel: bool, stale: bool) -> (String, String) {
    let vm = if find_last(log, &["vm: mode=jit", "VM=jit"]).is_some() {
        "jit"
    } else if find_last(log, &["vm: mode=game", "VM=game"]).is_some() {
        "game"
    } else {
        "n/a"
    };
    let world = if stale {
        "stale"
    } else if log.contains("World generated") {
        "generated"
    } else if sentinel {
        "pending"
    } else {
        "n/a"
    };
    (vm.to_string(), world.to_string())
}

fn find_last<'a>(log: &'a str, needles: &[&str]) -> Option<&'a str> {
    log.lines()
        .rev()
        .find(|line| needles.iter().any(|needle| line.contains(needle)))
}

fn judge_vm_world(vm: &str, world: &str, sentinel: bool, stale: bool) -> Level {
    if stale {
        return Level::Stale;
    }
    if vm == "n/a" {
        return Level::Unknown;
    }
    match world {
        "generated" => Level::Ok,
        "pending" if sentinel => Level::Ok,
        "n/a" if sentinel => Level::Ok,
        _ => Level::Unknown,
    }
}

fn sentinel_present(paths: &ServerPaths, config_path: &Path) -> bool {
    let mut candidates = vec![
        paths.lib.join("dstjit.running"),
        paths.lib.join("dstjit.alive"),
        paths.root.join("unsafedata").join("dstjit.alive"),
    ];
    if let Ok(text) = std::fs::read_to_string(config_path)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
    {
        for key in ["sentinel_dir", "sentinelDir"] {
            if let Some(dir) = value.get(key).and_then(|v| v.as_str()) {
                let dir = if Path::new(dir).is_absolute() {
                    PathBuf::from(dir)
                } else {
                    paths.root.join(dir)
                };
                candidates.push(dir.join("dstjit.alive"));
                candidates.push(dir.join("dstjit.running"));
            }
        }
    }
    candidates.into_iter().any(|path| path.exists())
}

fn marker_stale(paths: &ServerPaths, real: Option<&Path>) -> bool {
    let Some(real) = real else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(paths.lib.join("install.json")) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(marker) = value.get("real_build_id").and_then(|v| v.as_str()) else {
        return false;
    };
    build_id_sha16(real)
        .map(|current| current != marker)
        .unwrap_or(false)
}

fn real_binary(paths: &ServerPaths) -> Option<PathBuf> {
    let backup = paths.backup();
    if is_wrapper(&paths.entry) {
        backup.is_file().then_some(backup)
    } else {
        paths.entry.is_file().then(|| paths.entry.clone())
    }
}

fn evidence_boot(log: &str) -> String {
    for needle in ["boot: shim loaded", "boot: failed", "dlerror", "boot:"] {
        if let Some(line) = log.lines().find(|line| line.contains(needle)) {
            return line.trim().to_string();
        }
    }
    "n/a".into()
}

fn evidence_hook(log: &str) -> String {
    for needle in [
        "hook: chdir installed",
        "hook: chdir install failed",
        "hook: chdir not found",
        "installed injector startup hook",
    ] {
        if let Some(line) = log.lines().find(|line| line.contains(needle)) {
            return line.trim().to_string();
        }
    }
    "n/a".into()
}

fn evidence_inject(log: &str) -> String {
    for needle in [
        "inject: triggered by ../data",
        "Inject start",
        "Inject failed",
        "crash: previous run did not exit cleanly",
    ] {
        if let Some(line) = log.lines().find(|line| line.contains(needle)) {
            return line.trim().to_string();
        }
    }
    "n/a".into()
}

fn evidence_config(path: &Path, log: &str) -> String {
    if let Some(line) = log.lines().find(|line| line.contains("config:")) {
        return format!("{} source={}", line.trim(), path.display());
    }
    if path.is_file() {
        format!("source={}", path.display())
    } else {
        "n/a".into()
    }
}

fn evidence_verify(signature: &Path, real: Option<&Path>, log: &str) -> String {
    if let Ok(sig) = dstjit_sig::SignatureDb::load_frozen(signature)
        && let Some(real) = real
        && let Ok(bin) = build_id_sha16(real)
    {
        return format!(
            "build_id={} want={} db={}",
            sig.build_id.sha16,
            bin,
            signature.display()
        );
    }
    if let Some(line) = log
        .lines()
        .rev()
        .find(|line| line.contains("verify: build_id="))
    {
        return line.trim().to_string();
    }
    "n/a".into()
}
