//! 小型公共工具：统一退出码错误、时间戳、哈希、路径绝对化。

use std::fmt;
use std::path::Component;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use dstjit_sig::TARGET_SERVER_MODULE;

/// 命令失败：携带文档约定的退出码。
#[derive(Debug)]
pub struct CliError {
    pub code: u8,
    pub message: String,
}

impl CliError {
    pub fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(2, message)
    }

    pub fn steam(message: impl Into<String>) -> Self {
        Self::new(3, message)
    }

    pub fn signature(message: impl Into<String>) -> Self {
        Self::new(4, message)
    }

    pub fn install(message: impl Into<String>) -> Self {
        Self::new(5, message)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        Self::install(format!("I/O 失败: {e}"))
    }
}

impl From<anyhow::Error> for CliError {
    fn from(e: anyhow::Error) -> Self {
        Self::new(1, e.to_string())
    }
}

impl From<dstjit_common::Error> for CliError {
    fn from(e: dstjit_common::Error) -> Self {
        Self::new(1, e.to_string())
    }
}

impl From<serde_json::Error> for CliError {
    fn from(e: serde_json::Error) -> Self {
        Self::new(1, e.to_string())
    }
}

/// 服务器目录布局：所有子命令共用。
#[derive(Debug, Clone)]
pub struct ServerPaths {
    pub root: PathBuf,
    pub bin64: PathBuf,
    pub lib: PathBuf,
    pub entry: PathBuf,
}

impl ServerPaths {
    pub fn new(dir: &Path) -> Self {
        let root = absolutize(dir);
        let bin64 = root.join("bin64");
        Self {
            lib: bin64.join("lib64").join("dstjit"),
            entry: bin64.join(TARGET_SERVER_MODULE),
            bin64,
            root,
        }
    }

    pub fn backup(&self) -> PathBuf {
        append_suffix(&self.entry, "_1")
    }
}

/// wrapper 首部标记；用于判断入口是否由我们写入。
pub const WRAPPER_MARKER: &str = "# dstjit-wrapper v1";

pub fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.push_str(suffix);
    path.with_file_name(name)
}

pub fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.components().collect();
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(path)
        .components()
        .collect()
}

/// `$HOME/.klei`；没有 HOME 时返回 None。
pub fn home_klei_base() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(absolutize(&PathBuf::from(home).join(".klei")))
}

/// 专服的 `-conf_dir` 参数。
///
/// - 集群在默认 `~/.klei/DoNotStarveTogether` 下：返回 None（游戏自己用默认值）；
/// - 其他位置：返回**相对 `$HOME/.klei`** 的 conf 根目录（cluster 的父目录）。
pub fn conf_dir_for_cluster(cluster_root: &Path, klei_base: &Path) -> Option<PathBuf> {
    let cluster_root = absolutize(cluster_root);
    let base = absolutize(klei_base);
    let default_root = base.join("DoNotStarveTogether");
    if cluster_root.starts_with(&default_root) {
        return None;
    }
    let conf_root = cluster_root.parent().unwrap_or(&cluster_root);
    Some(relative_path(&base, conf_root))
}

/// 词法相对路径：`base` → `target`，不访问文件系统。
pub fn relative_path(base: &Path, target: &Path) -> PathBuf {
    let base: Vec<Component<'_>> = base.components().collect();
    let target: Vec<Component<'_>> = target.components().collect();
    let mut common = 0;
    while common < base.len() && common < target.len() && base[common] == target[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..base.len() {
        out.push("..");
    }
    for component in &target[common..] {
        out.push(component.as_os_str());
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// CLI 的 `--dir` 缺省：显式值 > `$DSTJIT_DIR` > 当前目录。
pub fn default_dir(explicit: Option<PathBuf>) -> PathBuf {
    let dir = explicit
        .or_else(|| std::env::var_os("DSTJIT_DIR").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    absolutize(&dir)
}

pub fn is_wrapper(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .map(|text| text.contains(WRAPPER_MARKER))
        .unwrap_or(false)
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(sha256_bytes(&bytes))
}

/// `build_id` 的短摘要：二进制 sha256 的前 16 位。
pub fn build_id_sha16(path: &Path) -> std::io::Result<String> {
    let hash = sha256_file(path)?;
    Ok(hash[..16].to_string())
}

pub fn unix_now() -> SystemTime {
    SystemTime::now()
}

pub fn rfc3339_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// 文件名用紧凑 UTC：`20261211T071233Z`。
pub fn compact_utc(time: SystemTime) -> String {
    let rfc = rfc3339_utc(time);
    rfc.chars().filter(|c| *c != '-' && *c != ':').collect()
}

/// Howard Hinnant 的 days → civil 算法；避免引入日期库。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_epoch() {
        assert_eq!(rfc3339_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn rfc3339_known() {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_704_067_200);
        assert_eq!(rfc3339_utc(t), "2024-01-01T00:00:00Z");
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn default_cluster_omits_conf_dir() {
        let base = Path::new("/home/jerry/.klei");
        let root = Path::new("/home/jerry/.klei/DoNotStarveTogether/Cluster_Baseline");
        assert_eq!(conf_dir_for_cluster(root, base), None);
    }

    #[test]
    fn custom_cluster_conf_dir_is_relative_to_klei() {
        let base = Path::new("/home/jerry/.klei");
        let root = Path::new("/tmp/saves-copy/Cluster_X");
        let conf = conf_dir_for_cluster(root, base).expect("conf dir");
        assert_eq!(conf, PathBuf::from("../../../tmp/saves-copy"));
        assert!(
            base.join(&conf)
                .join("Cluster_X")
                .ends_with("tmp/saves-copy/Cluster_X")
        );
    }

    #[test]
    fn nested_custom_cluster_stays_relative() {
        let base = Path::new("/home/jerry/.klei");
        let root = Path::new("/home/jerry/.klei/MySaves/Cluster_X");
        assert_eq!(
            conf_dir_for_cluster(root, base),
            Some(PathBuf::from("MySaves"))
        );
    }
}
