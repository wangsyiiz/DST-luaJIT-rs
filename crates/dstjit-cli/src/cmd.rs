//! `dstjit cmd`：把命令写进 run 建立的控制台 FIFO，可选等待日志响应。

use std::ffi::CString;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::cluster;
use crate::log::CliLog;
use crate::run::read_new_lines;
use crate::util::{CliError, ServerPaths, absolutize};

pub struct CmdOptions {
    pub dir: Option<PathBuf>,
    pub cluster: Option<String>,
    pub shard: Option<String>,
    pub wait: bool,
    pub timeout: String,
    pub strict: bool,
    /// 等待日志里出现该 marker（隐含 --wait），只返回命中的整行。
    pub marker: Option<String>,
    pub command: Vec<String>,
    pub text_file: Option<PathBuf>,
    pub json: bool,
}

pub fn run(opts: CmdOptions) -> Result<(), CliError> {
    let command_text = command_text(&opts)?;
    let dir = opts
        .dir
        .or_else(|| std::env::var_os("DSTJIT_DIR").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let dir = absolutize(&dir);
    let timeout = parse_timeout(&opts.timeout)
        .ok_or_else(|| CliError::usage(format!("非法 --timeout: {}", opts.timeout)))?;

    let paths = ServerPaths::new(&dir);
    let cluster = cluster::resolve(&paths.root, opts.cluster.as_deref())?;
    let selector = opts.shard.as_deref().unwrap_or("master");
    let selected = cluster::select_shards(&cluster, Some(selector))?;
    let log = paths
        .lib
        .is_dir()
        .then(|| CliLog::open(&paths.lib).ok())
        .flatten();

    let mut failed = false;
    let mut timeout_failed = false;
    for shard in selected {
        let channel = paths
            .lib
            .join(format!("console.{}.{}", cluster.name, shard.name));
        let log_path = paths
            .lib
            .join(format!("DSTJIT_{}_{}.log", cluster.name, shard.name));
        if !is_fifo(&channel) {
            if opts.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "shard": shard.name,
                        "error": "console channel not found",
                    })
                );
            } else {
                println!(
                    "ERROR shard={} channel={} console channel not found; start the server with dstjit run",
                    shard.name,
                    channel.display()
                );
            }
            if let Some(log) = &log {
                log.line(
                    "ERROR",
                    "cmd",
                    "CMD_NO_CHANNEL",
                    &format!("shard={} channel={}", shard.name, channel.display()),
                );
            }
            failed = true;
            continue;
        }

        let start = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
        match send_line(&channel, &command_text) {
            Ok(()) => {
                if !opts.json {
                    println!("sent shard={} channel={}", shard.name, channel.display());
                }
                if let Some(log) = &log {
                    log.line(
                        "INFO",
                        "cmd",
                        "CMD_SENT",
                        &format!(
                            "shard={} channel={} command={}",
                            shard.name,
                            channel.display(),
                            command_text
                        ),
                    );
                }
            }
            Err(e) => {
                if opts.json {
                    println!(
                        "{}",
                        serde_json::json!({
                            "ok": false,
                            "shard": shard.name,
                            "error": format!("send failed: {e}"),
                        })
                    );
                } else {
                    println!(
                        "ERROR shard={} channel={} send failed: {e}; start the server with dstjit run",
                        shard.name,
                        channel.display()
                    );
                }
                if let Some(log) = &log {
                    log.line(
                        "ERROR",
                        "cmd",
                        "CMD_SEND_FAILED",
                        &format!("shard={} {e}", shard.name),
                    );
                }
                failed = true;
                continue;
            }
        }

        let mut lines = Vec::new();
        let mut shard_timeout = false;
        if opts.wait || opts.marker.is_some() {
            let response = match &opts.marker {
                Some(marker) => wait_marker(&log_path, start, timeout, marker),
                None => wait_response(&log_path, start, timeout),
            };
            match response {
                Some(response) => {
                    for line in &response {
                        if !opts.json {
                            println!("[{}/{}] {line}", cluster.name, shard.name);
                        }
                        if let Some(log) = &log {
                            log.line(
                                "INFO",
                                "cmd",
                                "CMD_RESPONSE",
                                &format!("shard={} {line}", shard.name),
                            );
                        }
                    }
                    lines = response;
                }
                None => {
                    if !opts.json {
                        println!("[{}/{}] no output", cluster.name, shard.name);
                    }
                    if let Some(log) = &log {
                        log.line(
                            "WARN",
                            "cmd",
                            "CMD_TIMEOUT",
                            &format!("shard={} no output", shard.name),
                        );
                    }
                    if opts.strict {
                        timeout_failed = true;
                        shard_timeout = true;
                    }
                }
            }
        }
        if opts.json {
            let returncode = if shard_timeout { 4 } else { 0 };
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "shard": shard.name,
                    "returncode": returncode,
                    "lines": lines,
                })
            );
        }
    }

    if failed {
        return Err(CliError::new(2, ""));
    }
    if timeout_failed {
        return Err(CliError::new(4, ""));
    }
    Ok(())
}

fn command_text(opts: &CmdOptions) -> Result<String, CliError> {
    if let Some(path) = &opts.text_file {
        if !opts.command.is_empty() {
            return Err(CliError::usage("cmd: 位置参数与 --text-file 只能二选一"));
        }
        let mut text = String::new();
        if path == std::path::Path::new("-") {
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| CliError::usage(format!("cmd: 读取 stdin 失败: {e}")))?;
        } else {
            text = fs::read_to_string(path).map_err(|e| {
                CliError::usage(format!(
                    "cmd: 读取 --text-file {} 失败: {e}",
                    path.display()
                ))
            })?;
        }
        return Ok(text
            .trim_end_matches(|ch| ch == '\n' || ch == '\r')
            .to_string());
    }
    if opts.command.is_empty() {
        return Err(CliError::usage("cmd: 需要 Lua 参数或 --text-file"));
    }
    Ok(opts.command.join(" "))
}

pub(crate) fn is_fifo(path: &std::path::Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_fifo())
        .unwrap_or(false)
}

/// 向控制台 FIFO 写一行：`text + "\n"`。CLI 与 serve 共用。
pub(crate) fn send_line(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let mut data = String::with_capacity(text.len() + 1);
    data.push_str(text);
    data.push('\n');
    send_fifo(path, data.as_bytes())
}

fn send_fifo(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other("path contains NUL"))?;
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut written = 0usize;
    while written < data.len() {
        let n = unsafe { libc::write(fd, data[written..].as_ptr().cast(), data.len() - written) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            unsafe {
                libc::close(fd);
            }
            return Err(err);
        }
        written += n as usize;
    }
    unsafe {
        libc::close(fd);
    }
    Ok(())
}

pub(crate) fn wait_response(
    path: &std::path::Path,
    start: u64,
    timeout: Duration,
) -> Option<Vec<String>> {
    let deadline = Instant::now() + timeout;
    let mut offset = start;
    loop {
        let lines = read_new_lines(path, &mut offset);
        if !lines.is_empty() {
            return Some(lines);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn parse_timeout(text: &str) -> Option<Duration> {
    let text = text.trim();
    if let Some(ms) = text.strip_suffix("ms") {
        return ms.trim().parse::<u64>().ok().map(Duration::from_millis);
    }
    if let Some(secs) = text.strip_suffix('s') {
        return secs.trim().parse::<f64>().ok().map(Duration::from_secs_f64);
    }
    text.parse::<f64>().ok().map(Duration::from_secs_f64)
}

/// 等待发送后新增日志里出现 `marker`，返回命中该 marker 的整行；超时 None。
fn wait_marker(
    path: &std::path::Path,
    start: u64,
    timeout: Duration,
    marker: &str,
) -> Option<Vec<String>> {
    let deadline = Instant::now() + timeout;
    let mut offset = start;
    loop {
        for line in read_new_lines(path, &mut offset) {
            if let Some(position) = line.find(marker) {
                let before = line[..position].trim();
                // 忽略控制台把输入原样回显的 RemoteCommandInput 行。
                let marker_at_start =
                    before.is_empty() || before.ends_with(':') || before.ends_with(']');
                if !marker_at_start {
                    continue;
                }
                return Some(vec![line]);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timeouts() {
        assert_eq!(parse_timeout("5s"), Some(Duration::from_secs(5)));
        assert_eq!(parse_timeout("500ms"), Some(Duration::from_millis(500)));
        assert_eq!(parse_timeout("2"), Some(Duration::from_secs(2)));
        assert!(parse_timeout("bogus").is_none());
    }
}
