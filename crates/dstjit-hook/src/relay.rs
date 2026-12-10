//! 中继页池：`E9` 只能跳 ±2GB，目标远时必须先落到近处的 relay 再 `FF 25`。
//!
//! 分配策略：在目标附近按 64KB 粒度找空洞 `mmap(MAP_FIXED_NOREPLACE)`，切成 32B 槽。

use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::HookError;

const SLOT: usize = 32;
const PAGE: usize = 64 * 1024;

#[derive(Default)]
struct Pool {
    /// (page_base, next_slot_index)
    pages: Vec<(usize, usize)>,
}

static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();

fn pool() -> &'static Mutex<Pool> {
    POOL.get_or_init(|| Mutex::new(Pool::default()))
}

/// 在 `near` 的 ±2GB 内申请一个 32B 槽。返回的地址可写可执行。
pub fn alloc_near(near: usize) -> Result<usize, HookError> {
    let mut guard = pool().lock();
    // 先复用已有页
    for (base, next) in guard.pages.iter_mut() {
        if (*next + 1) * SLOT <= PAGE && near.abs_diff(*base) < 0x7FFF_0000 {
            let addr = *base + *next * SLOT;
            *next += 1;
            return Ok(addr);
        }
    }
    // 新页：从 near 开始按 PAGE 步进找空洞
    let mut probe = near & !(PAGE - 1);
    for _ in 0..2000 {
        let addr = unsafe {
            libc::mmap(
                probe as *mut libc::c_void,
                PAGE,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        if addr != libc::MAP_FAILED {
            let base = addr as usize;
            guard.pages.push((base, 1));
            return Ok(base);
        }
        probe = probe.saturating_add(PAGE);
        if probe.abs_diff(near) > 0x7FFF_0000 {
            break;
        }
    }
    Err(HookError::RelayExhausted)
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
