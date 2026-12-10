//! 就地改写函数入口：保存原始字节 → 写 `E9 rel32`（或 relay 跳板）。

use crate::relay;

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error("relay 页耗尽")]
    RelayExhausted,
    #[error("mprotect 失败: {0}")]
    Protect(std::io::Error),
    #[error("目标与跳板距离超过 ±2GB")]
    OutOfRange,
    #[error("尚未实现: {0}")]
    Todo(&'static str),
}

/// 已安装的 hook：保留原始字节以便还原。
#[derive(Debug)]
pub struct Installed {
    pub target: usize,
    pub trampoline: usize,
    original: Vec<u8>,
}

/// 把 `target` 入口改成跳到 `replacement`，返回可直调原函数的 trampoline。
///
/// TODO: 指令边界安全（若目标前 5 字节不足一条完整指令则需 relocate），
/// 目前只做"够 5 字节且无需重定位"的最短路径。
pub fn install(target: usize, replacement: usize) -> Result<Installed, HookError> {
    // 计算 rel32；超出 ±2GB 时经 relay 中转
    let rel = replacement as isize - (target as isize + 5);
    let jmp_target = if rel >= i32::MIN as isize && rel <= i32::MAX as isize {
        replacement
    } else {
        let slot = relay::alloc_near(target)?;
        write_abs_jump(slot, replacement)?;
        slot
    };

    let mut original = vec![0u8; 5];
    unsafe {
        std::ptr::copy_nonoverlapping(target as *const u8, original.as_mut_ptr(), 5);
    }

    let mut patch = vec![0xE9u8];
    let rel = jmp_target as isize - (target as isize + 5);
    patch.extend_from_slice(&(rel as i32).to_le_bytes());

    make_writable(target, 5)?;
    unsafe {
        std::ptr::copy_nonoverlapping(patch.as_ptr(), target as *mut u8, 5);
    }

    Ok(Installed { target, trampoline: 0, original })
}

pub fn uninstall(h: &Installed) -> Result<(), HookError> {
    make_writable(h.target, h.original.len())?;
    unsafe {
        std::ptr::copy_nonoverlapping(h.original.as_ptr(), h.target as *mut u8, h.original.len());
    }
    Ok(())
}

fn write_abs_jump(slot: usize, dest: usize) -> Result<(), HookError> {
    // FF 25 00 00 00 00 <dest64>
    let mut code = vec![0xFFu8, 0x25, 0, 0, 0, 0];
    code.extend_from_slice(&(dest as u64).to_le_bytes());
    make_writable(slot, code.len())?;
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), slot as *mut u8, code.len());
    }
    Ok(())
}

fn make_writable(addr: usize, len: usize) -> Result<(), HookError> {
    let page = 4096usize;
    let start = addr & !(page - 1);
    let end = (addr + len + page - 1) & !(page - 1);
    let rc = unsafe {
        libc::mprotect(
            start as *mut libc::c_void,
            end - start,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
        )
    };
    if rc != 0 {
        return Err(HookError::Protect(std::io::Error::last_os_error()));
    }
    Ok(())
}
