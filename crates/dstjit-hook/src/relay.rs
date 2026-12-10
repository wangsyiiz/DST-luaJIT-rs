//! 可执行页/中继槽池：`E9` 只能跳 ±2GB，目标远时必须先落到近处的 relay
//! 再 `FF 25` 绝对跳；trampoline 也放在目标附近的独立页里，保证 RIP 相对
//! 操作数在重定位后仍落在 ±2GB 内。
//!
//! 分配策略：在目标附近按 64KB 粒度找空洞 `mmap(MAP_FIXED_NOREPLACE)`。
//! relay 页切成 32B 槽；trampoline 页整页交给调用方。所有页写完后都恢复为
//! `PROT_READ|PROT_EXEC`，install 成功路径上不留下可写页。

use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::HookError;

const SLOT: usize = 32;
const PAGE: usize = 64 * 1024;
const PAGE_SIZE: usize = 4096;
const NEAR_LIMIT: usize = 0x7FFF_0000;

/// 只读 + 可执行。
pub(crate) const RX: i32 = libc::PROT_READ | libc::PROT_EXEC;
/// 读 + 写 + 执行（仅在写代码的瞬间使用）。
pub(crate) const RWX: i32 = RX | libc::PROT_WRITE;

/// 一块可执行页；由调用方负责最终 `free_page`。
#[derive(Debug, Clone, Copy)]
pub struct ExecPage {
    pub base: usize,
    pub len: usize,
}

#[derive(Default)]
struct Pool {
    /// (page_base, next_slot_index)
    pages: Vec<(usize, usize)>,
}

static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();

fn pool() -> &'static Mutex<Pool> {
    POOL.get_or_init(|| Mutex::new(Pool::default()))
}

/// 在 `near` 的 ±2GB 内申请一个 32B relay 槽。返回的地址可执行，但当前不可写。
pub fn alloc_near(near: usize) -> Result<usize, HookError> {
    let mut guard = pool().lock();
    // 先复用已有页
    for (base, next) in guard.pages.iter_mut() {
        if (*next + 1) * SLOT <= PAGE && near.abs_diff(*base) < NEAR_LIMIT {
            let addr = *base + *next * SLOT;
            *next += 1;
            return Ok(addr);
        }
    }
    // 新页：从 near 开始按 PAGE 步进找空洞
    let mut probe = near & !(PAGE - 1);
    for _ in 0..4096 {
        let addr = unsafe {
            libc::mmap(
                probe as *mut libc::c_void,
                PAGE,
                RWX,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        if addr != libc::MAP_FAILED {
            let base = addr as usize;
            if let Err(e) = set_prot(base, PAGE, RX) {
                unsafe {
                    libc::munmap(base as *mut libc::c_void, PAGE);
                }
                return Err(e);
            }
            guard.pages.push((base, 1));
            return Ok(base);
        }
        probe = probe.saturating_add(PAGE);
        if probe.abs_diff(near) > NEAR_LIMIT {
            break;
        }
    }
    Err(HookError::RelayExhausted)
}

/// 在 `near` 的 ±2GB 内申请一整页可执行内存，供 trampoline 使用。
pub fn alloc_exec_page_near(near: usize) -> Result<ExecPage, HookError> {
    let mut probe = near & !(PAGE - 1);
    for _ in 0..4096 {
        let addr = unsafe {
            libc::mmap(
                probe as *mut libc::c_void,
                PAGE,
                RWX,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        if addr != libc::MAP_FAILED {
            let base = addr as usize;
            if let Err(e) = set_prot(base, PAGE, RX) {
                unsafe {
                    libc::munmap(base as *mut libc::c_void, PAGE);
                }
                return Err(e);
            }
            return Ok(ExecPage { base, len: PAGE });
        }
        probe = probe.saturating_add(PAGE);
        if probe.abs_diff(near) > NEAR_LIMIT {
            break;
        }
    }
    Err(HookError::RelayExhausted)
}

/// 释放 trampoline 页。
pub fn free_page(page: ExecPage) {
    unsafe {
        libc::munmap(page.base as *mut libc::c_void, page.len);
    }
}

/// `FF 25 00 00 00 00 <addr64>`：绝对跳。
pub(crate) fn abs_jump_bytes(dest: usize) -> [u8; 14] {
    let mut code = [0u8; 14];
    code[0] = 0xFF;
    code[1] = 0x25;
    // code[2..6] 是 disp32 = 0
    code[6..14].copy_from_slice(&(dest as u64).to_le_bytes());
    code
}

/// 把 relay 槽写成到 `dest` 的绝对跳，并恢复页为只读可执行。
pub fn write_abs_jump(slot: usize, dest: usize) -> Result<(), HookError> {
    write_rx(slot, &abs_jump_bytes(dest))
}

/// 让一个 relay 槽失效（写 `int3`），但页仍保留给池管理。
pub fn invalidate(slot: usize) -> Result<(), HookError> {
    write_rx(slot, &[0xCC])
}

/// 写我们自己的可执行页：短暂 RWX，写完恢复 RX。
pub(crate) fn write_rx(addr: usize, bytes: &[u8]) -> Result<(), HookError> {
    if bytes.is_empty() {
        return Ok(());
    }
    set_prot(addr, bytes.len(), RWX)?;
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
    }
    set_prot(addr, bytes.len(), RX)
}

pub(crate) fn set_prot(addr: usize, len: usize, prot: i32) -> Result<(), HookError> {
    let (start, end) = page_range(addr, len);
    if end <= start {
        return Ok(());
    }
    let rc = unsafe { libc::mprotect(start as *mut libc::c_void, end - start, prot) };
    if rc != 0 {
        Err(HookError::Protect(std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

/// 查某一页当前的保护位（读 `/proc/self/maps`）；查不到时调用方用 RX 兜底。
pub(crate) fn page_protection(addr: usize) -> Option<i32> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    for line in maps.lines() {
        let mut fields = line.split_whitespace();
        let range = fields.next()?;
        let perms = fields.next()?;
        let (start, end) = range.split_once('-')?;
        let start = usize::from_str_radix(start, 16).ok()?;
        let end = usize::from_str_radix(end, 16).ok()?;
        if (start..end).contains(&addr) {
            let p = perms.as_bytes();
            let mut prot = 0;
            if p.first() == Some(&b'r') {
                prot |= libc::PROT_READ;
            }
            if p.get(1) == Some(&b'w') {
                prot |= libc::PROT_WRITE;
            }
            if p.get(2) == Some(&b'x') {
                prot |= libc::PROT_EXEC;
            }
            return Some(prot);
        }
    }
    None
}

fn page_range(addr: usize, len: usize) -> (usize, usize) {
    let start = addr & !(PAGE_SIZE - 1);
    let end = addr.saturating_add(len).saturating_add(PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_is_near_and_aligned() {
        let near = 0x7f00_0000_0000usize;
        let a = alloc_near(near).expect("relay alloc");
        assert_eq!(a % SLOT, 0);
        let _ = alloc_near(near).unwrap();
    }
}
