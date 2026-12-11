//! `dstjit steam install|update`：调用 steamcmd 拉取/更新专服。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::log::CliLog;
use crate::util::{CliError, ServerPaths, compact_utc, unix_now};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamAction {
    Install,
    Update,
}

impl SteamAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
        }
    }
}

pub struct SteamOptions {
    pub action: SteamAction,
    pub dir: PathBuf,
    pub app: u32,
    pub branch: String,
    pub validate: bool,
    pub steamcmd: Option<PathBuf>,
    pub user: String,
    pub yes: bool,
}

pub fn run(opts: SteamOptions) -> Result<(), CliError> {
    let _ = opts.yes; // 无交互命令，--yes 只为调用方一致性保留。
    if opts.user != "anonymous" {
        return Err(CliError::usage(format!(
            "--user 只接受 anonymous（实际 {}）",
            opts.user
        )));
    }
    if opts.branch.trim().is_empty() {
        return Err(CliError::usage("--branch 不能为空"));
    }

    let paths = ServerPaths::new(&opts.dir);
    std::fs::create_dir_all(&paths.root).map_err(|e| {
        CliError::install(format!(
            "无法创建或访问服务器目录 {}: {e}",
            paths.root.display()
        ))
    })?;
    let log = CliLog::open(&paths.lib)
        .map_err(|e| CliError::install(format!("无法创建日志目录 {}: {e}", paths.lib.display())))?;

    println!("app={}", opts.app);
    println!("branch={}", opts.branch);
    println!("dir={}", paths.root.display());

    let steamcmd = resolve_steamcmd(opts.steamcmd.as_deref()).ok_or_else(|| {
        CliError::steam("steamcmd 缺失或不可执行；用 --steamcmd <path> 或环境 DSTJIT_STEAMCMD 指定")
    })?;
    log.line(
        "INFO",
        "steam",
        "STEAM_BEGIN",
        &format!(
            "action={} steamcmd={} dir={} app={} branch={}",
            opts.action.as_str(),
            steamcmd.display(),
            paths.root.display(),
            opts.app,
            opts.branch
        ),
    );
    println!("step=steam steamcmd={}", steamcmd.display());

    let mut cmd = Command::new(&steamcmd);
    cmd.arg("+force_install_dir")
        .arg(&paths.root)
        .arg("+login")
        .arg("anonymous")
        .arg("+app_update")
        .arg(opts.app.to_string());
    if opts.branch != "public" {
        cmd.arg("-beta").arg(&opts.branch);
    }
    if opts.validate {
        cmd.arg("validate");
    }
    cmd.arg("+quit")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    println!("step=steam spawn");
    let output = cmd
        .output()
        .map_err(|e| CliError::steam(format!("无法启动 steamcmd {}: {e}", steamcmd.display())))?;

    let mut full = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        full.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    let raw_path = paths
        .lib
        .join(format!("steamcmd-{}.log", compact_utc(unix_now())));
    if let Err(e) = std::fs::write(&raw_path, &full) {
        log.line(
            "WARN",
            "steam",
            "STEAM_LOG_WRITE",
            &format!("{}: {e}", raw_path.display()),
        );
    }
    log.steam_raw(&full);

    let success_marker = format!("Success! App '{}' fully installed", opts.app);
    let uptodate_marker = format!("Success! App '{}' already up to date", opts.app);
    let ok = output.status.success()
        && (full.contains(&success_marker) || full.contains(&uptodate_marker));

    if !ok {
        log.line(
            "ERROR",
            "steam",
            "STEAM_FAILED",
            &format!(
                "exit={:?} has_success={} raw={}",
                output.status.code(),
                full.contains(&success_marker) || full.contains(&uptodate_marker),
                raw_path.display()
            ),
        );
        let lines: Vec<&str> = full.lines().collect();
        for line in lines.iter().rev().take(40).rev() {
            println!("steamcmd: {line}");
        }
        return Err(CliError::steam(format!(
            "steamcmd 失败（exit={:?}，完整输出 {}）",
            output.status.code(),
            raw_path.display()
        )));
    }

    let build_id = read_app_build_id(&paths.root, opts.app);
    log.line(
        "INFO",
        "steam",
        "STEAM_OK",
        &format!(
            "action={} build_id={} raw={}",
            opts.action.as_str(),
            build_id.as_deref().unwrap_or("n/a"),
            raw_path.display()
        ),
    );
    println!(
        "step=steam ok build_id={} raw={}",
        build_id.as_deref().unwrap_or("n/a"),
        raw_path.display()
    );
    Ok(())
}

pub(crate) fn resolve_steamcmd(explicit: Option<&Path>) -> Option<PathBuf> {
    // 顺序：--steamcmd > DSTJIT_STEAMCMD > PATH > 本机约定路径 > 常见位置。
    if let Some(path) = explicit {
        return is_executable(path).then(|| path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("DSTJIT_STEAMCMD").map(PathBuf::from)
        && is_executable(&path)
    {
        return Some(path);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join("steamcmd");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    for candidate in [
        "/home/jerry/source/steamcmd/steamcmd.sh",
        "/usr/local/bin/steamcmd",
        "/opt/steamcmd/steamcmd.sh",
    ] {
        let path = PathBuf::from(candidate);
        if is_executable(&path) {
            return Some(path);
        }
    }
    None
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

fn read_app_build_id(root: &Path, app: u32) -> Option<String> {
    let manifest = root
        .join("steamapps")
        .join(format!("appmanifest_{app}.acf"));
    let text = std::fs::read_to_string(manifest).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("\"buildid\"") {
            let value = rest.trim().trim_matches('"').trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}
