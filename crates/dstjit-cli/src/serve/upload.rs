//! `POST /api/saves/upload`：接收 cluster 目录 zip，校验后原子落到 `--saves-root`。

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::{Multipart, Query, State};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::serve::error::ApiError;
use crate::serve::state::AppState;
use crate::util::compact_utc;

pub const MAX_ZIP_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 20_000;
/// multipart 边界与字段头的余量。
pub const MAX_BODY_BYTES: usize = MAX_ZIP_BYTES as usize + 1024 * 1024;

pub async fn upload(
    State(state): State<AppState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let overwrite = query
        .get("overwrite")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));

    let saves_root = state.saves_root.clone();
    fs::create_dir_all(&saves_root).map_err(|err| {
        ApiError::internal(format!(
            "无法创建存档根目录 {}: {err}",
            saves_root.display()
        ))
    })?;
    let temp = TempDir::create(&saves_root)?;
    let zip_path = temp.path.join("upload.zip");

    let mut filename = None;
    let mut found = false;
    let mut total = 0u64;
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|err| ApiError::bad_request(format!("multipart 解析失败: {err}")))?
    {
        if field.name() != Some("file") {
            continue;
        }
        found = true;
        filename = field.file_name().map(ToString::to_string);
        let mut file = tokio::fs::File::create(&zip_path)
            .await
            .map_err(|err| ApiError::internal(format!("创建上传临时文件失败: {err}")))?;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|err| ApiError::bad_request(format!("读取上传内容失败: {err}")))?
        {
            total = total.saturating_add(chunk.len() as u64);
            if total > MAX_ZIP_BYTES {
                return Err(ApiError::bad_request("压缩包超过 512 MB"));
            }
            file.write_all(&chunk)
                .await
                .map_err(|err| ApiError::internal(format!("写入上传临时文件失败: {err}")))?;
        }
        file.flush()
            .await
            .map_err(|err| ApiError::internal(format!("写入上传临时文件失败: {err}")))?;
        break;
    }
    if !found {
        return Err(ApiError::bad_request("缺少 multipart 字段 file"));
    }
    if total == 0 {
        return Err(ApiError::bad_request("上传文件为空"));
    }

    let result = tokio::task::spawn_blocking(move || {
        extract_and_install(
            &saves_root,
            &temp.path,
            &zip_path,
            filename.as_deref(),
            overwrite,
        )
    })
    .await
    .map_err(|err| ApiError::internal(format!("上传任务失败: {err}")))??;
    Ok(Json(result))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn create(saves_root: &Path) -> Result<Self, ApiError> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = saves_root.join(format!(".upload-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&path)
            .map_err(|err| ApiError::internal(format!("创建临时目录失败: {err}")))?;
        Ok(Self { path })
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug)]
struct EntryInfo {
    components: Vec<String>,
    is_dir: bool,
}

fn extract_and_install(
    saves_root: &Path,
    temp_root: &Path,
    zip_path: &Path,
    filename: Option<&str>,
    overwrite: bool,
) -> Result<Value, ApiError> {
    let file = fs::File::open(zip_path)
        .map_err(|err| ApiError::internal(format!("打开上传文件失败: {err}")))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|err| ApiError::bad_request(format!("zip 解析失败: {err}")))?;

    let mut infos = Vec::with_capacity(archive.len());
    let mut declared = 0u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|err| ApiError::bad_request(format!("zip 条目读取失败: {err}")))?;
        let name = entry
            .name()
            .map_err(|err| ApiError::bad_request(format!("zip 条目名读取失败: {err}")))?
            .into_owned();
        if entry.is_symlink() {
            return Err(ApiError::bad_request(format!(
                "压缩包不允许符号链接条目: {}",
                name
            )));
        }
        let components = entry_components(&name)?;
        if entry.is_dir() {
            infos.push(EntryInfo {
                components,
                is_dir: true,
            });
            continue;
        }
        let size = entry.size();
        declared = declared.saturating_add(size);
        infos.push(EntryInfo {
            components,
            is_dir: false,
        });
    }
    check_limits(infos.len(), declared)?;

    let wrapper = top_level_wrapper(&infos);
    let stem = zip_stem(filename);
    let name = match &wrapper {
        Some(wrapper) => {
            if !valid_cluster_name(wrapper) {
                return Err(ApiError::bad_request(format!(
                    "压缩包顶层目录名不是合法 cluster 名: {wrapper}"
                )));
            }
            wrapper.clone()
        }
        None => stem
            .filter(|name| valid_cluster_name(name))
            .ok_or_else(|| ApiError::bad_request("无法从文件名或压缩包顶层目录确定 cluster 名"))?,
    };
    let target = saves_root.join(&name);
    if target.exists() && !overwrite {
        return Err(ApiError::conflict(format!("存档已存在: {name}")));
    }

    let tree = temp_root.join("tree");
    fs::create_dir_all(&tree)
        .map_err(|err| ApiError::internal(format!("创建解压目录失败: {err}")))?;
    let mut files = 0u64;
    let mut extracted = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| ApiError::bad_request(format!("zip 条目读取失败: {err}")))?;
        let name = entry
            .name()
            .map_err(|err| ApiError::bad_request(format!("zip 条目名读取失败: {err}")))?
            .into_owned();
        if entry.is_symlink() {
            return Err(ApiError::bad_request(format!(
                "压缩包不允许符号链接条目: {}",
                name
            )));
        }
        let mut components = entry_components(&name)?;
        if wrapper
            .as_deref()
            .is_some_and(|wrapper| components.first().is_some_and(|first| first == wrapper))
        {
            components.remove(0);
        }
        if components.is_empty() {
            if entry.is_dir() {
                continue;
            }
            return Err(ApiError::bad_request(format!(
                "压缩包条目路径为空: {}",
                name
            )));
        }
        let mut path = tree.clone();
        for component in &components {
            path.push(component);
        }
        if entry.is_dir() {
            fs::create_dir_all(&path)
                .map_err(|err| ApiError::internal(format!("创建目录失败: {err}")))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| ApiError::internal(format!("创建目录失败: {err}")))?;
        }
        let mut output = fs::File::create(&path)
            .map_err(|err| ApiError::internal(format!("写入解压文件失败: {err}")))?;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = entry
                .read(&mut buffer)
                .map_err(|err| ApiError::bad_request(format!("zip 解压失败: {err}")))?;
            if count == 0 {
                break;
            }
            extracted = extracted.saturating_add(count as u64);
            if extracted > MAX_EXTRACTED_BYTES {
                return Err(ApiError::bad_request("解压后总量超过 2 GB"));
            }
            output
                .write_all(&buffer[..count])
                .map_err(|err| ApiError::internal(format!("写入解压文件失败: {err}")))?;
        }
        files += 1;
    }
    if !tree.join("cluster.ini").is_file() {
        return Err(ApiError::bad_request("压缩包内缺少 cluster.ini"));
    }

    if target.exists() && !overwrite {
        return Err(ApiError::conflict(format!("存档已存在: {name}")));
    }
    let backup = if target.exists() {
        Some(backup_dir(&target)?)
    } else {
        None
    };
    if let Some(backup) = &backup {
        fs::rename(&target, backup)
            .map_err(|err| ApiError::internal(format!("备份原存档失败: {err}")))?;
    }
    if let Err(err) = fs::rename(&tree, &target) {
        if let Some(backup) = &backup {
            let _ = fs::rename(backup, &target);
        }
        return Err(ApiError::internal(format!("安装存档失败: {err}")));
    }

    Ok(json!({
        "cluster": name,
        "files": files,
        "size_mb": round_mb(extracted),
    }))
}

fn entry_components(raw: &str) -> Result<Vec<String>, ApiError> {
    if raw.contains('\0') {
        return Err(ApiError::bad_request("压缩包条目含 NUL 字符"));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(ApiError::bad_request(format!(
            "压缩包不允许绝对路径条目: {raw}"
        )));
    }
    let mut components = Vec::new();
    for component in raw.split(['/', '\\']) {
        match component {
            "" | "." => continue,
            ".." => {
                return Err(ApiError::bad_request(format!(
                    "压缩包不允许 .. 路径条目: {raw}"
                )));
            }
            component => components.push(component.to_string()),
        }
    }
    if components
        .first()
        .is_some_and(|component| component.len() >= 2 && component.as_bytes()[1] == b':')
    {
        return Err(ApiError::bad_request(format!(
            "压缩包不允许绝对路径条目: {raw}"
        )));
    }
    Ok(components)
}

fn top_level_wrapper(infos: &[EntryInfo]) -> Option<String> {
    let mut first = None::<String>;
    let mut has_root_file = false;
    let mut has_nested_or_dir = false;
    for info in infos {
        let Some(component) = info.components.first() else {
            return None;
        };
        match &first {
            Some(existing) if existing != component => return None,
            Some(_) => {}
            None => first = Some(component.clone()),
        }
        if !info.is_dir && info.components.len() == 1 {
            has_root_file = true;
        }
        if info.is_dir || info.components.len() > 1 {
            has_nested_or_dir = true;
        }
    }
    if has_root_file || !has_nested_or_dir {
        None
    } else {
        first
    }
}

fn zip_stem(filename: Option<&str>) -> Option<String> {
    let filename = filename?;
    let base = filename.rsplit(['/', '\\']).next()?;
    let stem = if base.to_ascii_lowercase().ends_with(".zip") {
        &base[..base.len() - 4]
    } else {
        base
    };
    (!stem.is_empty()).then(|| stem.to_string())
}

pub fn valid_cluster_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn check_limits(entries: usize, declared: u64) -> Result<(), ApiError> {
    if entries > MAX_ENTRIES {
        return Err(ApiError::bad_request(format!(
            "压缩包条目数超过上限 {MAX_ENTRIES}"
        )));
    }
    if declared > MAX_EXTRACTED_BYTES {
        return Err(ApiError::bad_request("解压后总量超过 2 GB"));
    }
    Ok(())
}

fn backup_dir(target: &Path) -> Result<PathBuf, ApiError> {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "save".into());
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let stamp = compact_utc(SystemTime::now());
    let mut candidate = parent.join(format!("{name}.bak.{stamp}"));
    let mut serial = 0u32;
    while candidate.exists() {
        serial += 1;
        candidate = parent.join(format!("{name}.bak.{stamp}.{serial}"));
    }
    Ok(candidate)
}

fn round_mb(bytes: u64) -> f64 {
    (bytes as f64 / 1_048_576.0 * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_zip_paths() {
        for raw in [
            "../cluster.ini",
            "Cluster_A/../../etc/passwd",
            "/etc/passwd",
            "\\windows\\system.ini",
            "C:/Windows/win.ini",
            "Cluster_A/\0evil",
        ] {
            assert!(entry_components(raw).is_err(), "{raw}");
        }
        assert_eq!(
            entry_components("Cluster_A/Master/server.ini").unwrap(),
            vec!["Cluster_A", "Master", "server.ini"]
        );
        assert_eq!(
            entry_components("./Cluster_A//cluster.ini").unwrap(),
            vec!["Cluster_A", "cluster.ini"]
        );
    }

    #[test]
    fn enforces_entry_and_size_limits() {
        assert!(check_limits(MAX_ENTRIES, 0).is_ok());
        assert!(check_limits(MAX_ENTRIES + 1, 0).is_err());
        assert!(check_limits(1, MAX_EXTRACTED_BYTES).is_ok());
        assert!(check_limits(1, MAX_EXTRACTED_BYTES + 1).is_err());
    }

    #[test]
    fn validates_cluster_name() {
        for name in ["Cluster_A", "A.b-c_1", "a"] {
            assert!(valid_cluster_name(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "a\\b", "中文", &"a".repeat(65)] {
            assert!(!valid_cluster_name(name), "{name}");
        }
    }

    #[test]
    fn derives_wrapper_and_filename_stem() {
        let infos = vec![
            EntryInfo {
                components: vec!["Cluster_A".into()],
                is_dir: true,
            },
            EntryInfo {
                components: vec!["Cluster_A".into(), "cluster.ini".into()],
                is_dir: false,
            },
        ];
        assert_eq!(top_level_wrapper(&infos).as_deref(), Some("Cluster_A"));
        let flat = vec![EntryInfo {
            components: vec!["cluster.ini".into()],
            is_dir: false,
        }];
        assert_eq!(top_level_wrapper(&flat), None);
        assert_eq!(
            zip_stem(Some("C:\\tmp\\Cluster_B.zip")).as_deref(),
            Some("Cluster_B")
        );
    }
}
