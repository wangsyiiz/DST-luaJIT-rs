//! 进程内自测：不碰专服，只对测试进程里的函数/自建 mmap 页装钩。
//!
//! 用一把全局锁串行化：多个用例会临时改写测试二进制自己的代码页。

use std::sync::Mutex;

use crate::{HookError, install, uninstall};

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn addr2(f: extern "C" fn(i32, i32) -> i32) -> usize {
    f as *const () as usize
}

fn addr0(f: extern "C" fn() -> u32) -> usize {
    f as *const () as usize
}

// T1/T5 用的普通 Rust 函数：乘法+加法，确保 prologue 至少 5 字节。
#[inline(never)]
extern "C" fn t1_original(a: i32, b: i32) -> i32 {
    let a = std::hint::black_box(a);
    let b = std::hint::black_box(b);
    a.wrapping_mul(7).wrapping_add(b) ^ 0x5A
}

#[inline(never)]
extern "C" fn t1_replacement(_a: i32, _b: i32) -> i32 {
    0x1234_5678
}

#[inline(never)]
extern "C" fn t2_replacement() -> u32 {
    0x99
}

#[inline(never)]
extern "C" fn t3_replacement() -> u32 {
    0
}

#[inline(never)]
extern "C" fn t4_replacement() -> u32 {
    0x42
}

#[inline(never)]
extern "C" fn t5_original(a: i32, b: i32) -> i32 {
    let a = std::hint::black_box(a);
    let b = std::hint::black_box(b);
    a.wrapping_mul(7).wrapping_add(b) ^ 0x5A
}

#[inline(never)]
extern "C" fn t5_replacement(_a: i32, _b: i32) -> i32 {
    0x2222
}

fn call2(addr: usize, a: i32, b: i32) -> i32 {
    let f: extern "C" fn(i32, i32) -> i32 =
        unsafe { std::mem::transmute(std::hint::black_box(addr)) };
    f(a, b)
}

fn call0(addr: usize) -> u32 {
    let f: extern "C" fn() -> u32 = unsafe { std::mem::transmute(std::hint::black_box(addr)) };
    f()
}

fn read16(addr: usize) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    unsafe {
        std::ptr::copy_nonoverlapping(addr as *const u8, bytes.as_mut_ptr(), 16);
    }
    bytes
}

struct Page {
    base: usize,
    len: usize,
}

impl Page {
    fn rwx(len: usize) -> Self {
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(
            p,
            libc::MAP_FAILED,
            "mmap: {}",
            std::io::Error::last_os_error()
        );
        Self {
            base: p as usize,
            len,
        }
    }

    fn fixed(base: usize, len: usize) -> Option<Self> {
        let p = unsafe {
            libc::mmap(
                base as *mut libc::c_void,
                len,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE,
                -1,
                0,
            )
        };
        (p != libc::MAP_FAILED).then_some(Self {
            base: p as usize,
            len,
        })
    }

    fn high() -> Option<Self> {
        for base in [0x7F00_0000_0000usize, 0x6E00_0000_0000, 0x5E00_0000_0000] {
            if let Some(page) = Self::fixed(base, 4096) {
                return Some(page);
            }
        }
        None
    }

    fn write(&self, offset: usize, bytes: &[u8]) {
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (self.base + offset) as *mut u8,
                bytes.len(),
            );
        }
    }

    fn fill(&self, byte: u8) {
        unsafe {
            std::ptr::write_bytes(self.base as *mut u8, byte, self.len);
        }
    }

    fn write_u32(&self, offset: usize, value: u32) {
        unsafe {
            std::ptr::write_unaligned((self.base + offset) as *mut u32, value);
        }
    }

    fn read(&self, offset: usize, len: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; len];
        unsafe {
            std::ptr::copy_nonoverlapping(
                (self.base + offset) as *const u8,
                bytes.as_mut_ptr(),
                len,
            );
        }
        bytes
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.base as *mut libc::c_void, self.len);
        }
    }
}

#[test]
fn t1_basic_hook_and_trampoline() {
    let _guard = lock();
    let addr = addr2(t1_original);
    let before = read16(addr);

    let inst = install(addr, addr2(t1_replacement)).expect("T1 install");
    assert!(!inst.via_relay);
    let target_prot = crate::relay::page_protection(addr).expect("target maps");
    assert_eq!(target_prot & libc::PROT_WRITE, 0, "install 后目标页仍可写");
    let tramp_prot = crate::relay::page_protection(inst.trampoline).expect("trampoline maps");
    assert_eq!(tramp_prot & libc::PROT_WRITE, 0, "trampoline 页仍可写");
    assert_eq!(call2(addr, 2, 3), 0x1234_5678, "replacement 未生效");

    let expected = 2i32.wrapping_mul(7).wrapping_add(3) ^ 0x5A;
    assert_eq!(
        call2(inst.trampoline, 2, 3),
        expected,
        "trampoline 行为变了"
    );

    uninstall(&inst).expect("T1 uninstall");
    assert_eq!(call2(addr, 2, 3), expected, "复原后原函数行为变了");
    assert_eq!(read16(addr), before, "复原后前 16 字节不一致");
}

#[test]
fn t2_relocates_rip_relative_lea() {
    let _guard = lock();
    let page = Page::rwx(4096);
    let func = page.base;
    let global = page.base + 0x100;
    let disp = (global as i64 - (func as i64 + 7)) as i32;

    // lea rax,[rip+disp32] ; mov eax,[rax] ; ret
    let mut code = vec![0x48, 0x8D, 0x05, 0, 0, 0, 0, 0x8B, 0x00, 0xC3];
    code[3..7].copy_from_slice(&disp.to_le_bytes());
    page.write(0, &code);
    page.write_u32(0x100, 42);

    let inst = install(func, addr0(t2_replacement)).expect("T2 install");
    assert_eq!(inst.displaced_len, 7, "应只搬走 7 字节的 lea");
    assert_eq!(call0(func), 0x99, "replacement 未生效");
    assert_eq!(
        call0(inst.trampoline),
        42,
        "RIP 相对 lea 未重定位到同一全局"
    );

    page.write_u32(0x100, 123);
    assert_eq!(call0(inst.trampoline), 123, "重定位后未读到同一全局");

    uninstall(&inst).expect("T2 uninstall");
}

#[test]
fn t3_short_function_rejected_and_untouched() {
    let _guard = lock();
    let page = Page::rwx(4096);
    page.fill(0xCC);
    // xor eax,eax ; ret —— 只有 3 字节，不够装 5 字节 E9。
    page.write(0, &[0x31, 0xC0, 0xC3]);
    let before = page.read(0, 16);

    let err = install(page.base, addr0(t3_replacement)).expect_err("短函数应拒绝");
    assert!(matches!(err, HookError::ShortFunction), "got {err:?}");
    assert_eq!(page.read(0, 16), before, "失败路径改动了目标内存");
}

#[test]
fn t4_far_replacement_uses_relay() {
    let _guard = lock();
    let page = Page::high().expect("无法映射高地址测试页");
    // mov eax,7 ; ret —— 6 字节，首个指令 5 字节。
    page.write(0, &[0xB8, 0x07, 0, 0, 0, 0xC3]);
    let before = page.read(0, 6);

    let replacement = addr0(t4_replacement);
    assert!(
        page.base.abs_diff(replacement) > 0x8000_0000,
        "测试页与 replacement 距离未超过 2GB"
    );

    let inst = install(page.base, replacement).expect("T4 install");
    assert!(inst.via_relay, "超距跳转应走 relay");
    let slot = inst.relay_slot.expect("relay slot");
    assert_eq!(
        unsafe { *(slot as *const u8) },
        0xFF,
        "relay 槽未写入 FF 绝对跳"
    );
    assert_eq!(call0(page.base), 0x42, "replacement 未生效");
    assert_eq!(call0(inst.trampoline), 7, "trampoline 未回到原函数");

    uninstall(&inst).expect("T4 uninstall");
    assert_eq!(unsafe { *(slot as *const u8) }, 0xCC, "relay 槽未失效");
    assert_eq!(page.read(0, 6), before, "复原后前 6 字节不一致");
}

#[test]
fn t5_uninstall_restores_and_reinstall_works() {
    let _guard = lock();
    let addr = addr2(t5_original);
    let before = read16(addr);

    let first = install(addr, addr2(t5_replacement)).expect("T5 install #1");
    assert_eq!(call2(addr, 1, 2), 0x2222);
    uninstall(&first).expect("T5 uninstall #1");
    assert_eq!(read16(addr), before, "第一次复原后前 16 字节不一致");

    let second = install(addr, addr2(t5_replacement)).expect("T5 install #2");
    assert_eq!(call2(addr, 1, 2), 0x2222);
    uninstall(&second).expect("T5 uninstall #2");
    assert_eq!(read16(addr), before, "第二次复原后前 16 字节不一致");
}
