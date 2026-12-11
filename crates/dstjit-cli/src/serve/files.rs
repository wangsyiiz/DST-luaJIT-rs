//! 控制台写盘工具：原子写 + 时间戳备份。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use crate::util::compact_utc;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 同目录 tmp + fsync + rename。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let serial = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp.{}.{serial}", std::process::id()));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all().ok();
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// 写前备份为 `<file>.bak.<UTC>`；文件不存在时返回 None。
pub fn backup(path: &Path) -> std::io::Result<Option<PathBuf>> {
    if !path.is_file() {
        return Ok(None);
    }
    let stamp = compact_utc(SystemTime::now());
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut candidate = parent.join(format!("{name}.bak.{stamp}"));
    let mut serial = 0u32;
    while candidate.exists() {
        serial += 1;
        candidate = parent.join(format!("{name}.bak.{stamp}.{serial}"));
    }
    fs::copy(path, &candidate)?;
    Ok(Some(candidate))
}

/// 原子写并返回备份路径：已有文件先备份。
pub fn write_with_backup(path: &Path, bytes: &[u8]) -> std::io::Result<Option<PathBuf>> {
    let backup = backup(path)?;
    write_atomic(path, bytes)?;
    Ok(backup)
}
