//! IO 劫持：让引擎从散文件/工坊目录读脚本，并处理 `scripts.zip`。
//!
//! 上游：`plugins/plugin_core_vm/io/gameio.cpp`（431 行）+ `DisableScriptZip()`
//! （把 `"DEV=databundles/scripts.zip"` 就地改成 `script1.zip`，`DontStarveInjector.cpp:253-262`）。

use std::io;
use std::path::{Path, PathBuf};

/// 原始常量（27 字节，不含结尾 NUL）。
pub const SCRIPTS_ZIP_OLD: &[u8] = b"DEV=databundles/scripts.zip";
/// 同长度目标常量（27 字节，不含结尾 NUL）。
pub const SCRIPTS_ZIP_NEW: &[u8] = b"DEV=databundles/script1.zip";

/// `scripts.zip` 原地改写结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectOutcome {
    /// 成功改成 `script1.zip`。
    Redirected,
    /// 内容不符或前置条件不满足，已安全跳过（页面未修改）。
    Skipped(String),
}

/// 工坊目录解析优先级：`-ugc_directory` → UGC 回调 → `workshop/content/322330`。
pub fn workshop_content_dir(game_root: &Path) -> PathBuf {
    game_root.join("workshop").join("content").join("322330")
}

/// 把进程内 `"DEV=databundles/scripts.zip\0"` 同长度原地改写为
/// `"DEV=databundles/script1.zip\0"`（27 字节，结尾 NUL 不写）。
///
/// 步骤：读当前内容 → 逐字节校验 → `mprotect` 该页 RW → 原地写 →
/// 回读校验 → 恢复原权限。任何一步失败都返回 `Err`/`Skipped`，**不 panic**；
/// 调用方只记 WARN，绝不因此阻止启动。
///
/// # Safety
/// `addr` 必须指向当前进程内可读的、至少 28 字节的内存（通常是 `.rodata`
/// 里那个字符串常量）。
pub unsafe fn redirect_scripts_zip(addr: usize) -> Result<RedirectOutcome, String> {
    if addr == 0 {
        return Err("地址为 0".into());
    }

    let mut current = [0u8; 28];
    // SAFETY: 由调用方保证 addr 至少 28 字节可读。
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, current.as_mut_ptr(), current.len());
    }
    if &current[..SCRIPTS_ZIP_OLD.len()] != SCRIPTS_ZIP_OLD || current[SCRIPTS_ZIP_OLD.len()] != 0 {
        return Ok(RedirectOutcome::Skipped(format!(
            "内容不符: {:?}",
            String::from_utf8_lossy(&current[..SCRIPTS_ZIP_OLD.len()])
        )));
    }

    let page = page_size();
    let start = addr & !(page - 1);
    let end = (addr + current.len() + page - 1) & !(page - 1);
    let len = end - start;
    let original = page_prot(addr).unwrap_or(libc::PROT_READ);

    // 1) 页改成 RW（记录原权限，稍后恢复）。
    if unsafe {
        libc::mprotect(
            start as *mut libc::c_void,
            len,
            libc::PROT_READ | libc::PROT_WRITE,
        )
    } != 0
    {
        return Err(format!("mprotect(RW) 失败: {}", io::Error::last_os_error()));
    }

    // 2) 同长度原地写（不写结尾 NUL）。
    // SAFETY: 上一步已把该页置为可写。
    unsafe {
        std::ptr::copy_nonoverlapping(
            SCRIPTS_ZIP_NEW.as_ptr(),
            addr as *mut u8,
            SCRIPTS_ZIP_NEW.len(),
        );
    }
    let mut written = [0u8; 27];
    // SAFETY: 同上，页仍可读。
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, written.as_mut_ptr(), written.len());
    }
    let write_ok = written.as_slice() == SCRIPTS_ZIP_NEW;

    // 3) 恢复原权限（原页至少可读；若解析失败按 R 处理）。
    let restore = if original & libc::PROT_READ == 0 {
        original | libc::PROT_READ
    } else {
        original
    };
    if unsafe { libc::mprotect(start as *mut libc::c_void, len, restore) } != 0 {
        return Err(format!(
            "mprotect(恢复) 失败: {}",
            io::Error::last_os_error()
        ));
    }

    if !write_ok {
        return Err("写入后回读不一致".into());
    }
    Ok(RedirectOutcome::Redirected)
}

/// TODO: 装 file interface 钩子（上游替换 `wFile_interface` / `file_interface`）。
pub fn install_file_hijack(_game_root: &Path) -> Result<(), String> {
    Err("io_hijack::install_file_hijack 尚未实现".into())
}

fn page_size() -> usize {
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size > 0 { size as usize } else { 4096 }
}

/// 从 `/proc/self/maps` 读 `addr` 所在页的 `PROT_*` 位；读不到返回 None。
fn page_prot(addr: usize) -> Option<i32> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    for line in maps.lines() {
        let mut fields = line.split_whitespace();
        let range = fields.next()?;
        let perms = fields.next()?;
        let (start, end) = range.split_once('-')?;
        let start = usize::from_str_radix(start, 16).ok()?;
        let end = usize::from_str_radix(end, 16).ok()?;
        if addr < start || addr >= end {
            continue;
        }
        let mut prot = 0;
        if perms.as_bytes().first() == Some(&b'r') {
            prot |= libc::PROT_READ;
        }
        if perms.as_bytes().get(1) == Some(&b'w') {
            prot |= libc::PROT_WRITE;
        }
        if perms.as_bytes().get(2) == Some(&b'x') {
            prot |= libc::PROT_EXEC;
        }
        return Some(prot);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::io::AsRawFd;

    fn anon_page(prot: i32) -> usize {
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                page_size(),
                prot,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(map, libc::MAP_FAILED, "mmap failed");
        map as usize
    }

    fn write_old(base: usize) {
        unsafe {
            std::ptr::copy_nonoverlapping(SCRIPTS_ZIP_OLD.as_ptr(), base as *mut u8, 27);
        }
    }

    fn read_28(base: usize) -> [u8; 28] {
        let mut buf = [0u8; 28];
        unsafe {
            std::ptr::copy_nonoverlapping(base as *const u8, buf.as_mut_ptr(), buf.len());
        }
        buf
    }

    #[test]
    fn redirects_in_place_and_restores_read_only_prot() {
        let base = anon_page(libc::PROT_READ | libc::PROT_WRITE);
        write_old(base);
        // 先降为只读，验证改写后会恢复成“原权限 R”。
        assert_eq!(
            unsafe { libc::mprotect(base as *mut libc::c_void, page_size(), libc::PROT_READ) },
            0
        );
        assert_eq!(page_prot(base), Some(libc::PROT_READ));

        let out = unsafe { redirect_scripts_zip(base) }.expect("redirect");
        assert_eq!(out, RedirectOutcome::Redirected);

        let cur = read_28(base);
        assert_eq!(&cur[..27], SCRIPTS_ZIP_NEW);
        assert_eq!(cur[27], 0, "结尾 NUL 必须保持不变");
        assert_eq!(page_prot(base), Some(libc::PROT_READ), "原权限必须恢复");

        unsafe { libc::munmap(base as *mut libc::c_void, page_size()) };
    }

    #[test]
    fn mismatched_content_is_skipped_and_untouched() {
        let base = anon_page(libc::PROT_READ | libc::PROT_WRITE);
        write_old(base);
        unsafe {
            *(base as *mut u8) = b'X';
        }
        let before = read_28(base);

        let out = unsafe { redirect_scripts_zip(base) }.expect("no hard error");
        assert!(matches!(out, RedirectOutcome::Skipped(_)), "{out:?}");
        assert_eq!(read_28(base), before, "内容不符时不得修改页面");

        unsafe { libc::munmap(base as *mut libc::c_void, page_size()) };
    }

    #[test]
    fn mprotect_denied_returns_err_without_panic_or_write() {
        let page = page_size();
        let path = std::env::temp_dir().join(format!(
            "dstjit-s2-ro-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let mut f = std::fs::File::create(&path).expect("create");
            let mut buf = vec![0u8; page];
            buf[..27].copy_from_slice(SCRIPTS_ZIP_OLD);
            f.write_all(&buf).expect("write");
            f.sync_all().expect("sync");
        }
        // O_RDONLY + MAP_SHARED：mprotect(PROT_WRITE) 会被内核拒绝（EACCES）。
        let file = OpenOptions::new().read(true).open(&path).expect("open");
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                page,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        assert_ne!(map, libc::MAP_FAILED, "mmap failed");
        let base = map as usize;
        let before = read_28(base);

        let err = unsafe { redirect_scripts_zip(base) }.expect_err("mprotect 必须失败");
        assert!(err.contains("mprotect"), "{err}");
        assert_eq!(read_28(base), before, "mprotect 失败时不得写入");

        unsafe { libc::munmap(base as *mut libc::c_void, page) };
        drop(file);
        let _ = std::fs::remove_file(&path);
    }
}
