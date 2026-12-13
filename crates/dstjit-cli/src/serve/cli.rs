//! 调用 `dstjit` CLI 子进程（serve 不再直接调用 crate 内的同名能力）。
//!
//! 只负责启动、写 stdin、收集 stdout/stderr；参数与 JSON 形状由各 API 模块决定。

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::serve::error::ApiError;
use crate::serve::mods::dstjit_bin_with_diag;

const STDERR_TAIL_LINES: usize = 8;

pub(crate) struct CliRun {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CliRun {
    pub(crate) fn stderr_tail(&self) -> String {
        stderr_tail(&self.stderr)
    }

    /// 解析单行/单块 JSON（`mod list` / `mod remove`）。
    pub(crate) fn json(&self) -> Result<Value, ApiError> {
        let text = self.stdout.trim();
        serde_json::from_str(text).map_err(|error| {
            ApiError::internal(format!(
                "dstjit 输出无法解析为 JSON: {error}；stderr: {}",
                self.stderr_tail()
            ))
        })
    }

    /// 解析每行一个 JSON（`cmd --json` 每个 shard 一行）。
    pub(crate) fn json_lines(&self) -> Result<Vec<Value>, ApiError> {
        let mut values = Vec::new();
        for line in self
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let value: Value = serde_json::from_str(line).map_err(|error| {
                ApiError::internal(format!(
                    "dstjit 输出行无法解析为 JSON: {error}: {line}；stderr: {}",
                    self.stderr_tail()
                ))
            })?;
            values.push(value);
        }
        Ok(values)
    }

    pub(crate) fn failure(&self, action: &str) -> ApiError {
        let tail = self.stderr_tail();
        if tail.is_empty() {
            ApiError::internal(format!("{action} 退出码 {:?}", self.code))
        } else {
            ApiError::internal(format!("{action} 退出码 {:?}: {tail}", self.code))
        }
    }
}

/// 用 serve 解析出的 dstjit 路径执行 CLI。
pub(crate) fn run(args: &[String], stdin: Option<&str>) -> Result<CliRun, ApiError> {
    let (bin, diag) = dstjit_bin_with_diag();
    run_with_bin(&bin, diag.as_deref(), args, stdin)
}

/// 与 [`run`] 相同，但超过 `timeout` 会杀掉子进程并返回 504。
pub(crate) fn run_with_timeout(args: &[String], timeout: Duration) -> Result<CliRun, ApiError> {
    let (bin, diag) = dstjit_bin_with_diag();
    run_with_bin_timeout(&bin, diag.as_deref(), args, timeout)
}

fn run_with_bin(
    bin: &Path,
    diag: Option<&str>,
    args: &[String],
    stdin: Option<&str>,
) -> Result<CliRun, ApiError> {
    let mut command = Command::new(bin);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = command.spawn().map_err(|error| {
        let hint = diag.map(|note| format!("（{note}）")).unwrap_or_default();
        ApiError::internal(format!(
            "无法启动 dstjit（{}）: {error}{hint}",
            bin.display()
        ))
    })?;

    let mut write_result = Ok(());
    if let Some(text) = stdin
        && let Some(mut input) = child.stdin.take()
    {
        write_result = input.write_all(text.as_bytes());
        drop(input);
    }
    let output = child
        .wait_with_output()
        .map_err(|error| ApiError::internal(format!("等待 dstjit 退出失败: {error}")))?;
    if let Err(error) = write_result {
        if output.status.success() {
            return Err(ApiError::internal(format!(
                "向 dstjit 写入 stdin 失败: {error}"
            )));
        }
    }
    Ok(CliRun {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn run_with_bin_timeout(
    bin: &Path,
    diag: Option<&str>,
    args: &[String],
    timeout: Duration,
) -> Result<CliRun, ApiError> {
    let mut command = Command::new(bin);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    let mut child = command.spawn().map_err(|error| {
        let hint = diag.map(|note| format!("（{note}）")).unwrap_or_default();
        ApiError::internal(format!(
            "无法启动 dstjit（{}）: {error}{hint}",
            bin.display()
        ))
    })?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ApiError::internal("无法读取 dstjit stdout"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ApiError::internal("无法读取 dstjit stderr"))?;
    let stdout_thread = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout.read_to_end(&mut buffer);
        buffer
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stderr.read_to_end(&mut buffer);
        buffer
    });

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ApiError::internal(format!("等待 dstjit 退出失败: {error}")));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            timed_out = true;
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    let cli_run = CliRun {
        success: status.map(|status| status.success()).unwrap_or(false),
        code: status.and_then(|status| status.code()),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    };
    if timed_out {
        return Err(ApiError::new(
            axum::http::StatusCode::GATEWAY_TIMEOUT,
            format!(
                "dstjit 子进程超时（{}ms）；stderr: {}",
                timeout.as_millis(),
                cli_run.stderr_tail()
            ),
        ));
    }
    Ok(cli_run)
}

fn stderr_tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines
        .iter()
        .rev()
        .take(STDERR_TAIL_LINES)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::stderr_tail;

    #[test]
    fn keeps_only_the_tail() {
        let text = (1..=12)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let tail = stderr_tail(&text);
        assert!(tail.starts_with("line 5 |"), "{tail}");
        assert!(tail.ends_with("line 12"), "{tail}");
        assert!(!tail.contains("line 4"), "{tail}");
    }
}
