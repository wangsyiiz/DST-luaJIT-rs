//! 就地改写函数入口：保存原始字节 → 写 `E9 rel32`（必要时经 relay 中转），
//! 同时返回可直调原函数的 trampoline。

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{relay, trampoline};

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error("relay/trampoline 页耗尽")]
    RelayExhausted,
    #[error("mprotect 失败: {0}")]
    Protect(std::io::Error),
    #[error("目标与跳板距离超过 ±2GB")]
    OutOfRange,
    #[error("目标函数太短，无法容纳 5 字节跳转")]
    ShortFunction,
    #[error("重定位超出 i32 范围")]
    RelocateOutOfRange,
    #[error("指令编码失败: {0}")]
    Encode(String),
    #[error("尚未实现: {0}")]
    Todo(&'static str),
}

/// 已安装的 hook：保留原始字节与资源句柄，`uninstall` 可逐字节复原。
#[derive(Debug)]
pub struct Installed {
    pub target: usize,
    pub trampoline: usize,
    pub original_bytes: Vec<u8>,
    pub displaced_len: usize,
    pub via_relay: bool,
    trampoline_page: Option<(usize, usize)>,
    pub(crate) relay_slot: Option<usize>,
    reverted: AtomicBool,
}

/// 把 `target` 入口改成跳到 `replacement`，返回可直调原函数的 trampoline。
///
/// 失败路径不会改动目标内存；成功路径上目标页恢复原保护位，relay/trampoline
/// 页恢复为 `PROT_READ|PROT_EXEC`。
pub fn install(target: usize, replacement: usize) -> Result<Installed, HookError> {
    let tramp = trampoline::build(target)?;
    let after = target.checked_add(5).ok_or(HookError::OutOfRange)?;

    let (rel, via_relay, relay_slot) = match rel32(after, replacement) {
        Some(rel) => (rel, false, None),
        None => {
            let slot = relay::alloc_near(target)?;
            if let Err(e) = relay::write_abs_jump(slot, replacement) {
                let _ = relay::invalidate(slot);
                return Err(e);
            }
            let rel = match rel32(after, slot) {
                Some(rel) => rel,
                None => {
                    let _ = relay::invalidate(slot);
                    return Err(HookError::OutOfRange);
                }
            };
            (rel, true, Some(slot))
        }
    };

    let mut patch = Vec::with_capacity(tramp.displaced_len);
    patch.push(0xE9);
    patch.extend_from_slice(&rel.to_le_bytes());
    if tramp.displaced_len > 5 {
        // 被搬走但不在 E9 覆盖范围内的尾部指令，用 NOP 填充，避免残留半条指令。
        patch.resize(tramp.displaced_len, 0x90);
    }

    let original_bytes = read_bytes(target, tramp.displaced_len)?;
    if let Err(e) = write_bytes_restore(target, &patch) {
        // 打补丁中途失败时尽力把原字节写回去，避免留下半装状态。
        let _ = write_bytes_restore(target, &original_bytes);
        if let Some(slot) = relay_slot {
            let _ = relay::invalidate(slot);
        }
        return Err(e);
    }

    let (trampoline, displaced_len, page_base, page_len) = tramp.into_parts();
    Ok(Installed {
        target,
        trampoline,
        original_bytes,
        displaced_len,
        via_relay,
        trampoline_page: Some((page_base, page_len)),
        relay_slot,
        reverted: AtomicBool::new(false),
    })
}

/// 逐字节复原目标入口；`via_relay` 时让 relay 槽失效并释放 trampoline 页。
///
/// 多次调用是幂等的（第二次起直接返回 Ok）。
pub fn uninstall(h: &Installed) -> Result<(), HookError> {
    if h.reverted.swap(true, Ordering::AcqRel) {
        return Ok(());
    }

    if let Err(e) = write_bytes_restore(h.target, &h.original_bytes) {
        // 复原失败时保留 relay/trampoline，让还装着的钩子继续可用。
        h.reverted.store(false, Ordering::Release);
        return Err(e);
    }
    if let Some(slot) = h.relay_slot {
        let _ = relay::invalidate(slot);
    }
    if let Some((base, len)) = h.trampoline_page {
        unsafe {
            libc::munmap(base as *mut libc::c_void, len);
        }
    }
    Ok(())
}

fn read_bytes(addr: usize, len: usize) -> Result<Vec<u8>, HookError> {
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut bytes = vec![0u8; len];
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, bytes.as_mut_ptr(), len);
    }
    Ok(bytes)
}

/// 写目标页并恢复它原来的保护位（按页分别恢复，兼容跨页 prologue）。
fn write_bytes_restore(addr: usize, bytes: &[u8]) -> Result<(), HookError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let start = addr & !0xFFF;
    let end = (addr + bytes.len() + 0xFFF) & !0xFFF;
    let saved: Vec<(usize, i32)> = (start..end)
        .step_by(4096)
        .map(|page| (page, relay::page_protection(page).unwrap_or(relay::RX)))
        .collect();

    relay::set_prot(addr, bytes.len(), relay::RWX)?;
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
    }
    let mut first_err = None;
    for (page, prot) in saved {
        if let Err(e) = relay::set_prot(page, 1, prot) {
            first_err.get_or_insert(e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn rel32(next_ip: usize, dest: usize) -> Option<i32> {
    let diff = dest as i128 - next_ip as i128;
    if (i32::MIN as i128..=i32::MAX as i128).contains(&diff) {
        Some(diff as i32)
    } else {
        None
    }
}
