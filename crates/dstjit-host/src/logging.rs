//! 日志：追加文件 + 每行 `ts level key: ...` 前缀。
//!
//! 文件名按进程角色区分：`DSTJIT_<role>.log`。角色由宿主 exe 名与
//! `/proc/self/cmdline` 里的 `-shard` 决定（nullrenderer ⇒ master/caves）。
//! `DSTJIT_LOG_PATH` 可显式覆盖（测试/特殊部署用）。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static ROLE: OnceLock<String> = OnceLock::new();

/// 当前进程角色：`master` / `caves` / 其它 exe 的 stem。
pub fn role() -> &'static str {
    ROLE.get_or_init(role_from_process)
}

/// 命令行 `-shard` 的原始值（不做小写/清洗）；没有时返回 `None`。
pub fn shard_name() -> Option<String> {
    shard_arg()
}

/// 固定日志绝对路径：显式覆盖优先，否则 cwd 下 `DSTJIT_<role>.log`。
pub fn log_path() -> &'static PathBuf {
    LOG_PATH.get_or_init(|| {
        let raw = std::env::var_os("DSTJIT_LOG_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let _ = role();
                PathBuf::from(format!("DSTJIT_{}.log", role()))
            });
        absolutize(raw)
    })
}

/// 追加一行，自动加 `ts level` 前缀；失败静默。
pub fn append_line(level: &str, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = writeln!(file, "{} {level} {line}", timestamp());
    }
}

/// 初始化 env_logger（完整注入链后续仍可用）。
pub fn init(default_level: &str) {
    let filter = std::env::var("DSTJIT_LOG").unwrap_or_else(|_| default_level.to_string());
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(filter))
        .target(env_logger::Target::Stdout)
        .try_init();
}

fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}", now.as_secs(), now.subsec_millis())
}

fn absolutize(path: PathBuf) -> PathBuf {
    let joined = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    joined.components().collect()
}

fn role_from_process() -> String {
    let exe = std::fs::read_link("/proc/self/exe")
        .or_else(|_| std::env::current_exe())
        .unwrap_or_else(|_| PathBuf::from("server"));
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "server".into());
    role_from(&name, shard_arg().as_deref())
}

/// 纯角色判定（可单测）：exe 名含 nullrenderer ⇒ `-shard` 或 master；
/// 其它 exe 优先 `-shard`，否则用 exe stem。
pub(crate) fn role_from(exe_name: &str, shard: Option<&str>) -> String {
    let lower = exe_name.to_ascii_lowercase();
    if lower.contains("nullrenderer") {
        return sanitize(shard.unwrap_or("master"), "master");
    }
    if let Some(shard) = shard {
        return sanitize(shard, "master");
    }
    let stem = Path::new(exe_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "server".into());
    sanitize(&stem, "server")
}

fn sanitize(value: &str, fallback: &str) -> String {
    let out: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

fn shard_arg() -> Option<String> {
    let bytes = std::fs::read("/proc/self/cmdline").ok()?;
    let args: Vec<String> = bytes
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "-shard" || arg == "--shard" {
            return iter.next().cloned();
        }
        if let Some(value) = arg.strip_prefix("-shard=") {
            return Some(value.to_string());
        }
        if let Some(value) = arg.strip_prefix("--shard=") {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_nullrenderer_defaults_to_master() {
        assert_eq!(
            role_from("dontstarve_dedicated_server_nullrenderer_x64", None),
            "master"
        );
        assert_eq!(
            role_from(
                "dontstarve_dedicated_server_nullrenderer_x64",
                Some("caves")
            ),
            "caves"
        );
    }

    #[test]
    fn role_other_exe_uses_shard_or_stem() {
        assert_eq!(role_from("smoke_exe", None), "smoke_exe");
        assert_eq!(role_from("smoke_exe", Some("master")), "master");
        assert_eq!(role_from("smoke_exe", Some("caves")), "caves");
    }
}
