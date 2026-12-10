//! 壳：Linux `LD_PRELOAD` 的 `libdstjit_shim.so`。
//!
//! 只做一件小事（`docs/03-injection.md` §8.1）：
//! `.init_array` 里用 `dladdr` 找到自己的目录 → `dlopen` 同目录的
//! `libdstjit_host.so` → `dlsym("HookStartupEntry")` → 调用。
//!
//! 任何失败都只往日志追加一行 `boot: shim loaded`，然后安静返回；
//! 绝不影响被测进程的退出码或执行流。

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

type HookStartupEntryFn = unsafe extern "C" fn() -> bool;

fn log_path() -> PathBuf {
    let path = std::env::var_os("DSTJIT_LOG_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("DSTJIT_{}.log", role_from_process())));
    let joined = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    joined.components().collect()
}

fn append_boot_line() {
    let path = log_path();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} INFO boot: shim loaded", timestamp());
    }
}

fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}", now.as_secs(), now.subsec_millis())
}

fn role_from_process() -> String {
    let exe = std::fs::read_link("/proc/self/exe").unwrap_or_default();
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "server".into());
    role_from(&name, shard_arg().as_deref())
}

fn role_from(exe_name: &str, shard: Option<&str>) -> String {
    let lower = exe_name.to_ascii_lowercase();
    if lower.contains("nullrenderer") {
        return sanitize(shard.unwrap_or("master"), "master");
    }
    if let Some(shard) = shard {
        return sanitize(shard, "master");
    }
    let stem = Path::new(exe_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "server".into());
    sanitize(&stem, "server")
}

fn sanitize(value: &str, fallback: &str) -> String {
    let out: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

fn shard_arg() -> Option<String> {
    let bytes = std::fs::read("/proc/self/cmdline").ok()?;
    let args: Vec<String> = bytes
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .collect();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "-shard" || arg == "--shard" {
            return iter.next().cloned();
        }
        if let Some(value) = arg.strip_prefix("-shard=") {
            return Some(value.to_string());
        }
        if let Some(value) = arg.strip_prefix("--shard=") {
            return Some(value.to_string());
        }
    }
    None
}

fn own_dir() -> Option<PathBuf> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let addr = dstjit_shim_bootstrap as *const () as *const c_void;
    let ok = unsafe { libc::dladdr(addr, &mut info) };
    if ok == 0 || info.dli_fname.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(info.dli_fname) }.to_bytes();
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    path.parent().map(Path::to_path_buf)
}

fn host_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DSTJIT_HOST") {
        return Some(PathBuf::from(path));
    }
    own_dir().map(|dir| dir.join("libdstjit_host.so"))
}

fn bootstrap_inner() -> c_int {
    append_boot_line();

    let Some(path) = host_path() else {
        return 1;
    };
    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return 1;
    };
    let handle = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if handle.is_null() {
        return 1;
    }

    let sym = unsafe { libc::dlsym(handle, c"HookStartupEntry".as_ptr()) };
    if sym.is_null() {
        return 1;
    }

    let entry: HookStartupEntryFn = unsafe { std::mem::transmute(sym) };
    if unsafe { entry() } { 0 } else { 1 }
}

fn bootstrap() -> c_int {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(bootstrap_inner)).unwrap_or(1)
}

/// 手工验证入口（`LD_PRELOAD` 时也会被 `.init_array` 调一次）。
#[unsafe(no_mangle)]
pub extern "C" fn dstjit_shim_bootstrap() -> c_int {
    bootstrap()
}

unsafe extern "C" fn init() {
    let _ = bootstrap();
}

// 进程加载本 .so 时自动跑一次（等价上游 stub 的静态初始化器）。
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: unsafe extern "C" fn() = init;

#[allow(dead_code)]
fn _assert_c_char(_: *const c_char) {}
