//! GitHub Release 解析、下载校验、`~/.dstjit` 缓存与 zip 解压。

use std::fs;
use std::io::{BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::util::{CliError, absolutize, sha256_file};

pub const REPO: &str = "wangsyiiz/DST-luaJIT-rs";
pub const JIT_ZIP: &str = "dstjit-jit-linux-x64.zip";
pub const CLI_ZIP: &str = "dstjit-cli-linux-x64.zip";
pub const SHA256SUMS: &str = "SHA256SUMS";
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const LUA51REF_NAME: &str = "liblua51ref-gcc9.so";

#[derive(Debug, Clone)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    pub fn asset_url(&self, name: &str) -> Result<String, CliError> {
        if let Some(asset) = self.assets.iter().find(|asset| asset.name == name) {
            return Ok(asset.url.clone());
        }
        let mut names: Vec<&str> = self.assets.iter().map(|asset| asset.name.as_str()).collect();
        names.sort_unstable();
        let available = if names.is_empty() {
            "无".to_string()
        } else {
            names.join(", ")
        };
        Err(CliError::new(
            6,
            format!("release {} 缺少资源 {name}（已有: {available}）", self.tag),
        ))
    }
}

#[derive(Debug, Clone)]
pub struct VersionInfo {
    pub version: String,
    pub commit: Option<String>,
}

/// 去掉 release tag 的前导 `v`（只去一个）。
pub fn normalize_version(value: &str) -> &str {
    let trimmed = value.trim();
    trimmed.strip_prefix('v').unwrap_or(trimmed)
}

pub fn embedded_version() -> &'static str {
    env!("DSTJIT_VERSION")
}

pub fn embedded_commit() -> &'static str {
    env!("DSTJIT_GIT_COMMIT")
}

pub fn validate_tag(tag: &str) -> Result<(), CliError> {
    if tag.is_empty()
        || tag.len() > 128
        || tag == "."
        || tag == ".."
        || tag.contains("..")
        || !tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
    {
        return Err(CliError::usage(format!("非法 release tag: {tag:?}")));
    }
    Ok(())
}

pub fn api_base() -> String {
    std::env::var("DSTJIT_GITHUB_API_BASE")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string())
}

pub fn github_token() -> Option<String> {
    for key in ["GITHUB_TOKEN", "GH_TOKEN", "DSTJIT_GITHUB_TOKEN"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn dstjit_home() -> Result<PathBuf, CliError> {
    if let Some(value) = std::env::var_os("DSTJIT_HOME").filter(|value| !value.is_empty()) {
        return Ok(absolutize(Path::new(&value)));
    }
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CliError::new(
                6,
                "无法确定缓存目录：环境变量 HOME 与 DSTJIT_HOME 均未设置",
            )
        })?;
    Ok(absolutize(&PathBuf::from(home).join(".dstjit")))
}

pub fn ensure_home_dir(home: &Path) -> Result<(), CliError> {
    fs::create_dir_all(home)
        .map_err(|error| CliError::new(6, format!("无法创建缓存目录 {}: {error}", home.display())))?;
    fs::set_permissions(home, fs::Permissions::from_mode(0o700))
        .map_err(|error| CliError::new(6, format!("无法设置缓存目录权限 {}: {error}", home.display())))?;
    Ok(())
}

/// 缓存 zip 路径：默认 latest 用 `~/.dstjit/dstjit-jit-linux-x64.zip`；
/// 指定 `--tag` 时用 `~/.dstjit/<tag>-dstjit-jit-linux-x64.zip`。
pub fn jit_cache_path(tag: Option<&str>) -> Result<PathBuf, CliError> {
    let home = dstjit_home()?;
    match tag {
        Some(tag) => {
            validate_tag(tag)?;
            Ok(home.join(format!("{tag}-{JIT_ZIP}")))
        }
        None => Ok(home.join(JIT_ZIP)),
    }
}

fn tail_text(raw: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim();
    if text.len() <= max {
        text.to_string()
    } else {
        text[text.len() - max..].to_string()
    }
}

fn body_snippet(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.len() <= 240 {
        trimmed.to_string()
    } else {
        format!("{}...", &trimmed[..240])
    }
}

fn http_status_error(context: &str, url: &str, status: u16, body: &str) -> CliError {
    let hint = match status {
        401 => {
            "未授权：token 缺失或无效；私有仓库请设置 GITHUB_TOKEN/GH_TOKEN/DSTJIT_GITHUB_TOKEN"
        }
        403 => {
            "禁止访问：token 权限不足或触发限流；私有仓库请设置 GITHUB_TOKEN/GH_TOKEN/DSTJIT_GITHUB_TOKEN"
        }
        404 => {
            "资源不存在（release/tag/asset 不存在）；私有仓库需设置 token（GITHUB_TOKEN/GH_TOKEN/DSTJIT_GITHUB_TOKEN）"
        }
        _ => "请求失败",
    };
    let mut message = format!("{context}: HTTP {status} {hint}（{url}）");
    if !body.is_empty() {
        message.push_str(&format!(": {body}"));
    }
    CliError::new(6, message)
}

fn curl_common(command: &mut Command, token: Option<&str>, accept: &str) {
    command
        .arg("-sS")
        .arg("-L")
        .arg("--connect-timeout")
        .arg("15")
        .arg("-H")
        .arg("User-Agent: dstjit")
        .arg("-H")
        .arg(format!("Accept: {accept}"));
    if let Some(token) = token {
        command.arg("-H").arg(format!("Authorization: Bearer {token}"));
    }
}

fn http_get_bytes(url: &str, context: &str) -> Result<Vec<u8>, CliError> {
    let token = github_token();
    let mut command = Command::new("curl");
    curl_common(&mut command, token.as_deref(), "application/vnd.github+json");
    command
        .arg("--max-time")
        .arg("60")
        .arg("-w")
        .arg("\n%{http_code}")
        .arg(url);
    let output = command
        .output()
        .map_err(|error| CliError::new(6, format!("无法启动 curl（{context}）: {error}")))?;
    if !output.status.success() {
        let stderr = tail_text(&output.stderr, 600);
        let suffix = if stderr.is_empty() {
            format!("exit={:?}", output.status.code())
        } else {
            format!("exit={:?}: {stderr}", output.status.code())
        };
        return Err(CliError::new(
            6,
            format!("{context} 请求失败（curl {suffix}）"),
        ));
    }
    let stdout = output.stdout;
    let split = stdout.iter().rposition(|byte| *byte == b'\n');
    let (body, status) = match split {
        Some(index) => {
            let status = String::from_utf8_lossy(&stdout[index + 1..])
                .trim()
                .parse::<u16>()
                .unwrap_or(0);
            (stdout[..index].to_vec(), status)
        }
        None => (stdout, 0),
    };
    if !(200..300).contains(&status) {
        return Err(http_status_error(
            context,
            url,
            status,
            &body_snippet(&body),
        ));
    }
    Ok(body)
}

pub fn fetch_text(url: &str, context: &str) -> Result<Vec<u8>, CliError> {
    http_get_bytes(url, context)
}

fn http_download(url: &str, dest: &Path, context: &str) -> Result<(), CliError> {
    let token = github_token();
    let mut command = Command::new("curl");
    curl_common(&mut command, token.as_deref(), "application/octet-stream");
    command
        .arg("--max-time")
        .arg("600")
        .arg("-o")
        .arg(dest)
        .arg("-w")
        .arg("%{http_code}")
        .arg(url);
    let output = command
        .output()
        .map_err(|error| CliError::new(6, format!("无法启动 curl（{context}）: {error}")))?;
    let status = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    if !output.status.success() {
        let _ = fs::remove_file(dest);
        let stderr = tail_text(&output.stderr, 600);
        let suffix = if stderr.is_empty() {
            format!("exit={:?}", output.status.code())
        } else {
            format!("exit={:?}: {stderr}", output.status.code())
        };
        return Err(CliError::new(
            6,
            format!("{context} 下载失败（curl {suffix}）"),
        ));
    }
    if !(200..300).contains(&status) {
        let snippet = fs::read(dest)
            .map(|bytes| body_snippet(&bytes))
            .unwrap_or_default();
        let _ = fs::remove_file(dest);
        return Err(http_status_error(context, url, status, &snippet));
    }
    Ok(())
}

pub fn parse_release_json(value: &Value, context: &str) -> Result<Release, CliError> {
    let tag = value
        .get("tag_name")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| CliError::new(6, format!("release JSON 缺少 tag_name（{context}）")))?;
    let assets = value
        .get("assets")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name").and_then(|value| value.as_str())?;
                    let url = item
                        .get("browser_download_url")
                        .and_then(|value| value.as_str())
                        .or_else(|| item.get("url").and_then(|value| value.as_str()))?;
                    Some(ReleaseAsset {
                        name: name.to_string(),
                        url: url.to_string(),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(Release {
        tag: tag.to_string(),
        version: normalize_version(tag).to_string(),
        assets,
    })
}

pub fn resolve_release(tag: Option<&str>) -> Result<Release, CliError> {
    let base = api_base();
    let url = match tag {
        Some(tag) => {
            validate_tag(tag)?;
            format!("{base}/repos/{REPO}/releases/tags/{tag}")
        }
        None => format!("{base}/repos/{REPO}/releases/latest"),
    };
    let body = http_get_bytes(&url, "解析 GitHub release")?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|error| CliError::new(6, format!("release JSON 无法解析（{url}）: {error}")))?;
    parse_release_json(&value, &url)
}

pub fn sha256_from_sums(text: &str, filename: &str) -> Result<String, CliError> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next().unwrap_or("").trim();
        let name = parts
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('*');
        if name == filename {
            if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return Ok(hash.to_ascii_lowercase());
            }
            return Err(CliError::new(
                6,
                format!("{SHA256SUMS} 中 {filename} 的 sha256 格式非法: {hash}"),
            ));
        }
    }
    Err(CliError::new(
        6,
        format!("{SHA256SUMS} 中找不到 {filename}"),
    ))
}

pub fn verify_sha256(path: &Path, expected: &str, label: &str) -> Result<(), CliError> {
    let actual = sha256_file(path).map_err(|error| {
        CliError::new(6, format!("计算 {label} sha256 失败 {}: {error}", path.display()))
    })?;
    let expected = expected.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(CliError::new(
            6,
            format!(
                "{label} sha256 校验失败: {} 期望 {expected} 实际 {actual}",
                path.display()
            ),
        ));
    }
    Ok(())
}

/// 下载 `SHA256SUMS` 校验目标 zip，再以临时文件 + rename 原子落缓存；
/// 校验失败不会留下缓存文件。
pub fn download_verified_zip(
    zip_url: &str,
    sums_url: &str,
    filename: &str,
    dest: &Path,
) -> Result<(), CliError> {
    let sums_bytes = http_get_bytes(sums_url, "下载 SHA256SUMS")?;
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let expected = sha256_from_sums(&sums_text, filename)?;

    let parent = dest
        .parent()
        .ok_or_else(|| CliError::new(6, format!("缓存路径没有父目录: {}", dest.display())))?;
    ensure_home_dir(parent)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{filename}.tmp.{}.{nanos}", std::process::id()));
    download_verified_zip_file(zip_url, &expected, filename, &tmp)?;
    if let Err(error) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(CliError::new(
            6,
            format!("写入缓存 {} 失败: {error}", dest.display()),
        ));
    }
    Ok(())
}

/// 已拿到 SHA256SUMS 中的期望值时，下载并校验到指定路径（失败会删掉目标文件）。
pub fn download_verified_zip_file(
    zip_url: &str,
    expected: &str,
    filename: &str,
    dest: &Path,
) -> Result<(), CliError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            CliError::new(6, format!("无法创建目录 {}: {error}", parent.display()))
        })?;
    }
    if let Err(error) = http_download(zip_url, dest, "下载 release 资源") {
        let _ = fs::remove_file(dest);
        return Err(error);
    }
    if let Err(error) = verify_sha256(dest, expected, filename) {
        let _ = fs::remove_file(dest);
        return Err(error);
    }
    Ok(())
}

pub struct ExtractedZip {
    dir: PathBuf,
}

impl ExtractedZip {
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for ExtractedZip {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn safe_entry_path(name: &str) -> Result<PathBuf, CliError> {
    let path = Path::new(name);
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CliError::new(
                    6,
                    format!("zip 含非法路径条目: {name:?}"),
                ));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(CliError::new(6, format!("zip 条目路径为空: {name:?}")));
    }
    Ok(out)
}

/// 解压 zip 到临时目录并确认 required 文件都在根目录；返回的临时目录在 Drop 时清理。
pub fn extract_zip(zip_path: &Path, required: &[&str], label: &str) -> Result<ExtractedZip, CliError> {
    let file = fs::File::open(zip_path)
        .map_err(|error| CliError::new(6, format!("打开 zip 失败 {}: {error}", zip_path.display())))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|error| CliError::new(6, format!("zip 解析失败 {}: {error}", zip_path.display())))?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "dstjit-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)
        .map_err(|error| CliError::new(6, format!("无法创建临时目录 {}: {error}", dir.display())))?;

    let result = (|| -> Result<(), CliError> {
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| {
                CliError::new(6, format!("读取 zip 条目失败（{index}）: {error}"))
            })?;
            let name = entry
                .name()
                .map_err(|error| CliError::new(6, format!("读取 zip 条目名失败: {error}")))?
                .into_owned();
            if entry.is_symlink() {
                return Err(CliError::new(6, format!("zip 不允许符号链接条目: {name}")));
            }
            let relative = safe_entry_path(&name)?;
            let dest = dir.join(&relative);
            if entry.is_dir() {
                fs::create_dir_all(&dest).map_err(|error| {
                    CliError::new(6, format!("创建目录失败 {}: {error}", dest.display()))
                })?;
                continue;
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    CliError::new(6, format!("创建目录失败 {}: {error}", parent.display()))
                })?;
            }
            let mut out = fs::File::create(&dest).map_err(|error| {
                CliError::new(6, format!("创建文件失败 {}: {error}", dest.display()))
            })?;
            std::io::copy(&mut entry, &mut out).map_err(|error| {
                CliError::new(6, format!("解压 {name} 失败: {error}"))
            })?;
            out.flush().ok();
            let mode = entry.unix_mode().map(|mode| mode & 0o777).unwrap_or(0o644);
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).map_err(|error| {
                CliError::new(6, format!("设置权限失败 {}: {error}", dest.display()))
            })?;
        }

        let missing: Vec<&str> = required
            .iter()
            .copied()
            .filter(|name| !dir.join(name).is_file())
            .collect();
        if !missing.is_empty() {
            return Err(CliError::new(
                5,
                format!(
                    "zip {} 缺少所需产物: {}",
                    zip_path.display(),
                    missing.join(", ")
                ),
            ));
        }
        Ok(())
    })();

    match result {
        Ok(()) => Ok(ExtractedZip { dir }),
        Err(error) => {
            let _ = fs::remove_dir_all(&dir);
            Err(error)
        }
    }
}

pub fn read_zip_entry(zip_path: &Path, name: &str) -> Result<Option<Vec<u8>>, CliError> {
    let file = fs::File::open(zip_path)
        .map_err(|error| CliError::new(6, format!("打开 zip 失败 {}: {error}", zip_path.display())))?;
    let mut archive = zip::ZipArchive::new(BufReader::new(file))
        .map_err(|error| CliError::new(6, format!("zip 解析失败 {}: {error}", zip_path.display())))?;
    let mut entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => {
            return Err(CliError::new(
                6,
                format!("读取 zip 条目 {name} 失败 {}: {error}", zip_path.display()),
            ));
        }
    };
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|error| CliError::new(6, format!("读取 zip 条目 {name} 失败: {error}")))?;
    Ok(Some(bytes))
}

pub fn parse_version_text(text: &str) -> Option<VersionInfo> {
    let mut version = None;
    let mut commit = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("version=") {
            version = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("commit=") {
            commit = Some(value.trim().to_string());
        }
    }
    if let Some(version) = version.filter(|value| !value.is_empty()) {
        return Some(VersionInfo {
            version,
            commit: commit.filter(|value| !value.is_empty()),
        });
    }
    let first = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut parts = first.split_whitespace();
    let mut first_token = parts.next()?;
    if first_token == "dstjit" {
        first_token = parts.next()?;
    }
    let version = first_token.to_string();
    let commit = parts
        .next()
        .map(|value| value.trim_matches(|c| c == '(' || c == ')').to_string())
        .filter(|value| !value.is_empty());
    Some(VersionInfo { version, commit })
}

pub fn read_version_from_zip(zip_path: &Path) -> Result<Option<VersionInfo>, CliError> {
    let Some(bytes) = read_zip_entry(zip_path, "VERSION")? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok(parse_version_text(&text))
}

/// 把 release 目录里的 `liblua51ref-gcc9.so` 同步到 `~/.dstjit/liblua51ref-gcc9.so`，
/// 让 CLI 脱离仓库 artifacts 后仍能解析 PUC 参考库。
pub fn persist_lua51ref(home: &Path, release_dir: &Path) -> Result<Option<PathBuf>, CliError> {
    let src = release_dir.join(LUA51REF_NAME);
    if !src.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(&src)
        .map_err(|error| CliError::new(6, format!("读取 {} 失败: {error}", src.display())))?;
    ensure_home_dir(home)?;
    let dest = home.join(LUA51REF_NAME);
    let unchanged = fs::read(&dest)
        .map(|existing| existing == bytes)
        .unwrap_or(false);
    if !unchanged {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let tmp = home.join(format!(
            ".{LUA51REF_NAME}.tmp.{}.{nanos}",
            std::process::id()
        ));
        {
            let mut file = fs::File::create(&tmp).map_err(|error| {
                CliError::new(6, format!("创建临时文件 {} 失败: {error}", tmp.display()))
            })?;
            file.write_all(&bytes).map_err(|error| {
                CliError::new(6, format!("写入临时文件 {} 失败: {error}", tmp.display()))
            })?;
            file.sync_all().ok();
        }
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(|error| {
            CliError::new(6, format!("设置权限 {} 失败: {error}", tmp.display()))
        })?;
        if let Err(error) = fs::rename(&tmp, &dest) {
            let _ = fs::remove_file(&tmp);
            return Err(CliError::new(
                6,
                format!("写入 {} 失败: {error}", dest.display()),
            ));
        }
    }
    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_version_strips_single_v() {
        assert_eq!(normalize_version("v0.2.0"), "0.2.0");
        assert_eq!(normalize_version("0.2.0"), "0.2.0");
        assert_eq!(normalize_version(" vv1 "), "v1");
    }

    #[test]
    fn parses_sha256sums() {
        let text = "\
aaaa  dstjit-jit-linux-x64.zip
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  dstjit-cli-linux-x64.zip
";
        assert_eq!(
            sha256_from_sums(text, "dstjit-cli-linux-x64.zip").unwrap(),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert!(sha256_from_sums(text, "missing.zip").is_err());
    }

    #[test]
    fn parses_version_text() {
        let info = parse_version_text("version=0.2.0\ncommit=abcdef123456\n").unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.commit.as_deref(), Some("abcdef123456"));
        let info = parse_version_text("dstjit 0.3.0 (deadbeef)\n").unwrap();
        assert_eq!(info.version, "0.3.0");
        assert_eq!(info.commit.as_deref(), Some("deadbeef"));
    }
}
