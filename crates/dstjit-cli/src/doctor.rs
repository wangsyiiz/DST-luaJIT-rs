//! `dstjit doctor`：只读环境自检，逐项 PASS/WARN/FAIL；任一 FAIL ⇒ 5。

use std::collections::BTreeSet;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::steam;
use crate::util::{CliError, ServerPaths, build_id_sha16, is_wrapper};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Pass,
    Warn,
    Fail,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }

    fn json_str(self) -> &'static str {
        match self {
            Self::Pass => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

struct Check {
    name: &'static str,
    level: Level,
    detail: String,
}

pub struct DoctorOptions {
    pub dir: PathBuf,
    pub steamcmd: Option<PathBuf>,
    pub json: bool,
}

pub fn run(opts: DoctorOptions) -> Result<(), CliError> {
    let paths = ServerPaths::new(&opts.dir);
    if !paths.root.exists() {
        return Err(CliError::install(format!(
            "目录不存在: {}",
            paths.root.display()
        )));
    }

    let checks = vec![
        check_steamcmd(opts.steamcmd.as_deref()),
        check_arch_glibc(),
        check_ports(&paths.root),
        check_writable(&paths),
        check_signature(&paths),
        check_wrapper(&paths),
        check_disk(&paths.root),
    ];

    if opts.json {
        return run_json(&checks);
    }

    let mut failed = false;
    for check in &checks {
        println!(
            "{:<12} {}  {}",
            check.name,
            check.level.as_str(),
            check.detail
        );
        if check.level == Level::Fail {
            failed = true;
        }
    }
    if failed {
        Err(CliError::install("doctor 存在 FAIL 项"))
    } else {
        Ok(())
    }
}

fn run_json(checks: &[Check]) -> Result<(), CliError> {
    let mut ok_count = 0usize;
    let mut warn_count = 0usize;
    let mut fail_count = 0usize;
    let checks_json: Vec<serde_json::Value> = checks
        .iter()
        .map(|check| {
            match check.level {
                Level::Pass => ok_count += 1,
                Level::Warn => warn_count += 1,
                Level::Fail => fail_count += 1,
            }
            serde_json::json!({
                "name": check.name,
                "level": check.level.json_str(),
                "evidence": check.detail,
            })
        })
        .collect();
    let value = serde_json::json!({
        "ok": fail_count == 0,
        "checks": checks_json,
        "summary": {
            "ok": ok_count,
            "warn": warn_count,
            "fail": fail_count,
        },
    });
    println!(
        "{}",
        serde_json::to_string(&value)
            .map_err(|e| CliError::install(format!("doctor JSON 序列化失败: {e}")))?
    );
    if fail_count > 0 {
        // 保持退出码 5；空 message 让 main 不打印人类文本。
        Err(CliError::new(5, String::new()))
    } else {
        Ok(())
    }
}

fn check_steamcmd(explicit: Option<&Path>) -> Check {
    match steam::resolve_steamcmd(explicit) {
        Some(path) => Check {
            name: "steamcmd",
            level: Level::Pass,
            detail: path.display().to_string(),
        },
        None => Check {
            name: "steamcmd",
            level: Level::Fail,
            detail: "未找到可用的 steamcmd；用 --steamcmd 或 DSTJIT_STEAMCMD 指定".into(),
        },
    }
}

fn check_arch_glibc() -> Check {
    let arch = std::env::consts::ARCH;
    if arch != "x86_64" {
        return Check {
            name: "platform",
            level: Level::Fail,
            detail: format!("当前架构 {arch}；只支持 x86_64"),
        };
    }
    let glibc = Command::new("ldd")
        .arg("--version")
        .output()
        .ok()
        .map(|out| {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            text
        });
    match glibc {
        Some(text)
            if text.to_ascii_lowercase().contains("glibc")
                || text.to_ascii_lowercase().contains("gnu libc") =>
        {
            Check {
                name: "platform",
                level: Level::Pass,
                detail: format!("x86_64 glibc ({})", first_line(&text)),
            }
        }
        Some(text) => Check {
            name: "platform",
            level: Level::Warn,
            detail: format!("x86_64，但未识别到 glibc: {}", first_line(&text)),
        },
        None => Check {
            name: "platform",
            level: Level::Warn,
            detail: "x86_64；无法执行 ldd 判定 glibc".into(),
        },
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("n/a").trim()
}

fn check_ports(root: &Path) -> Check {
    let clusters = find_cluster_inis(root);
    let mut ports = BTreeSet::new();
    for ini in &clusters {
        ports.insert(read_server_port(ini).unwrap_or(10999));
    }
    if ports.is_empty() {
        ports.insert(10999);
    }
    let mut details = Vec::new();
    let mut occupied = Vec::new();
    for port in &ports {
        match TcpListener::bind(("0.0.0.0", *port)) {
            Ok(listener) => {
                drop(listener);
                details.push(format!("{port}=free"));
            }
            Err(e) => {
                occupied.push(port);
                details.push(format!("{port}=in-use({e})"));
            }
        }
    }
    let detail = details.join(", ");
    if !occupied.is_empty() {
        Check {
            name: "ports",
            level: Level::Warn,
            detail: format!("{detail}（可能正是运行中的服务器）"),
        }
    } else if clusters.is_empty() {
        Check {
            name: "ports",
            level: Level::Warn,
            detail: format!("未找到 cluster.ini，按默认端口检查: {detail}"),
        }
    } else {
        Check {
            name: "ports",
            level: Level::Pass,
            detail,
        }
    }
}

fn find_cluster_inis(root: &Path) -> Vec<PathBuf> {
    let base = root.join("DoNotStarveTogether");
    let mut found = Vec::new();
    collect_inis(&base, 0, &mut found);
    found
}

fn collect_inis(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    let path = dir.join("cluster.ini");
    if path.is_file() {
        found.push(path);
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_inis(&path, depth + 1, found);
        }
    }
}

fn read_server_port(path: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_network = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_network = line.eq_ignore_ascii_case("[NETWORK]");
            continue;
        }
        if !in_network {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("server_port") {
            return value.trim().parse().ok();
        }
    }
    None
}

fn check_writable(paths: &ServerPaths) -> Check {
    let mut targets = Vec::new();
    if paths.root.is_dir() {
        targets.push(paths.root.clone());
    }
    if paths.lib.is_dir() {
        targets.push(paths.lib.clone());
    }
    for target in &targets {
        if !is_writable(target) {
            return Check {
                name: "writable",
                level: Level::Fail,
                detail: format!("不可写: {}", target.display()),
            };
        }
    }
    Check {
        name: "writable",
        level: Level::Pass,
        detail: targets
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn is_writable(path: &Path) -> bool {
    Command::new("test")
        .arg("-w")
        .arg(path)
        .status()
        .map(|status| status.success())
        .unwrap_or_else(|_| {
            std::fs::metadata(path)
                .map(|m| !m.permissions().readonly())
                .unwrap_or(false)
        })
}

fn check_signature(paths: &ServerPaths) -> Check {
    let real = if is_wrapper(&paths.entry) {
        paths.backup()
    } else {
        paths.entry.clone()
    };
    if !real.is_file() {
        return Check {
            name: "signature",
            level: Level::Warn,
            detail: format!("未找到当前真身: {}", real.display()),
        };
    }
    let sig_path = paths.lib.join("signatures_server.json");
    if !sig_path.is_file() {
        return Check {
            name: "signature",
            level: Level::Warn,
            detail: format!("缺少签名库 {}（先 install/update）", sig_path.display()),
        };
    }
    let db = match dstjit_sig::SignatureDb::load_frozen(&sig_path) {
        Ok(db) => db,
        Err(e) => {
            return Check {
                name: "signature",
                level: Level::Fail,
                detail: format!("签名库无法解析 {}: {e}", sig_path.display()),
            };
        }
    };
    let bin = match build_id_sha16(&real) {
        Ok(bin) => bin,
        Err(e) => {
            return Check {
                name: "signature",
                level: Level::Fail,
                detail: format!("无法读取真身 {}: {e}", real.display()),
            };
        }
    };
    if db.build_id.sha16 == bin {
        Check {
            name: "signature",
            level: Level::Pass,
            detail: format!("build_id={bin}"),
        }
    } else {
        Check {
            name: "signature",
            level: Level::Fail,
            detail: format!(
                "build_id 不匹配 db={} bin={}（重跑 dstjit update 重签）",
                db.build_id.sha16, bin
            ),
        }
    }
}

fn check_wrapper(paths: &ServerPaths) -> Check {
    let entry_is_wrapper = is_wrapper(&paths.entry);
    let backup = paths.backup();
    match (entry_is_wrapper, backup.is_file()) {
        (true, true) => Check {
            name: "wrapper",
            level: Level::Pass,
            detail: format!("entry=wrapper backup={}", backup.display()),
        },
        (true, false) => Check {
            name: "wrapper",
            level: Level::Fail,
            detail: format!("入口是 wrapper 但备份缺失: {}", backup.display()),
        },
        (false, _) => Check {
            name: "wrapper",
            level: Level::Warn,
            detail: "尚未安装 dstjit wrapper".into(),
        },
    }
}

fn check_disk(root: &Path) -> Check {
    let output = Command::new("df").arg("-P").arg(root).output();
    let Ok(output) = output else {
        return Check {
            name: "disk",
            level: Level::Warn,
            detail: "无法执行 df".into(),
        };
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let Some(line) = text.lines().nth(1) else {
        return Check {
            name: "disk",
            level: Level::Warn,
            detail: "df 输出无法解析".into(),
        };
    };
    let fields: Vec<&str> = line.split_whitespace().collect();
    let Some(avail_kb) = fields.get(3).and_then(|v| v.parse::<u64>().ok()) else {
        return Check {
            name: "disk",
            level: Level::Warn,
            detail: "df 输出无法解析".into(),
        };
    };
    let gib = avail_kb as f64 / 1024.0 / 1024.0;
    let level = if avail_kb < 2 * 1024 * 1024 {
        Level::Warn
    } else {
        Level::Pass
    };
    Check {
        name: "disk",
        level,
        detail: format!("{gib:.1} GiB available"),
    }
}
