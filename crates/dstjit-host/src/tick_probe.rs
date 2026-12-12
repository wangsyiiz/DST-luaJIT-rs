//! Host 侧每帧（tick）耗时打点：`DSTJIT_TICK_PROBE=1` 时启用。
//!
//! 路线：在 host 侧钩住 `lua_pcall` 入口拿到 `lua_State*`；等全局
//! `scheduler` 出现后注入一段 Lua，包装真实的每 tick 入口（用
//! `rawget(_G, ...)` 绕开 strict 的 `__index`）。本 build 的 scheduler
//! 对象没有 `Update` 方法：`update.lua` 的全局 `Update` 调
//! `RunScheduler(tick)`，后者调 `scheduler:OnTick` + `scheduler:Run`，
//! 所以优先包装全局 `RunScheduler`。包装体每次 tick 调用 host 注册的
//! C 函数，用 `clock_gettime(CLOCK_MONOTONIC)` 采样。
//!
//! 为什么不直接按 `lua_pcall` 次数统计：引擎一帧内会多次 `lua_pcall`
//! （主循环和脚本内部都在用），既没有稳定的“第 N 次就是新帧”，也无法
//! 把帧更新时间从其它 pcall 中分离出来。包装每 tick 入口后一个 tick
//! 恰好一个样本，且计时仍由 host 的单调时钟完成。

use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_void};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use parking_lot::Mutex;

use crate::config::Config;
use crate::logging;

type LuaState = *mut c_void;
type LuaCFunction = unsafe extern "C" fn(LuaState) -> c_int;

const ENV: &str = "DSTJIT_TICK_PROBE";
const WINDOW: usize = 600;
const LUA_GLOBALSINDEX: c_int = -10002;

const CHUNK: &[u8] = br#"
if rawget(_G, "__dstjit_tick_patched") then return 4 end
local now = dstjit_tick_now
local sample = dstjit_tick_sample
if type(now) ~= "function" or type(sample) ~= "function" then return 5 end

local function timed(fn)
  return function(...)
    local t0 = now()
    local r = fn(...)
    sample(now() - t0)
    return r
  end
end

-- DST real per-tick entry: update.lua's global Update calls RunScheduler(tick),
-- which calls scheduler:OnTick + scheduler:Run. The scheduler object has no
-- Update method in this build.
local run_scheduler = rawget(_G, "RunScheduler")
if type(run_scheduler) == "function" then
  rawset(_G, "RunScheduler", timed(run_scheduler))
  rawset(_G, "__dstjit_tick_patched", 3)
  return 3
end

local sched = rawget(_G, "scheduler")
if type(sched) == "table" then
  local key = nil
  if type(sched.Run) == "function" then
    key = "Run"
  elseif type(sched.Update) == "function" then
    key = "Update"
  end
  if key then
    local orig = sched[key]
    sched[key] = timed(function(self, ...) return orig(self, ...) end)
    rawset(_G, "__dstjit_tick_patched", 6)
    return 6
  end
end

local update = rawget(_G, "Update")
if type(update) == "function" then
  rawset(_G, "Update", timed(update))
  rawset(_G, "__dstjit_tick_patched", 7)
  return 7
end
if type(sched) ~= "table" then return 0 end
return 2
"#;

const CHUNK_NAME: &[u8] = b"@dstjit_tick_probe\0";

struct TickApi {
    gettop: unsafe extern "C" fn(LuaState) -> c_int,
    settop: unsafe extern "C" fn(LuaState, c_int),
    pushnumber: unsafe extern "C" fn(LuaState, f64),
    pushcclosure: unsafe extern "C" fn(LuaState, LuaCFunction, c_int),
    setfield: unsafe extern "C" fn(LuaState, c_int, *const c_char),
    loadbuffer: unsafe extern "C" fn(LuaState, *const c_char, usize, *const c_char) -> c_int,
    tonumber: unsafe extern "C" fn(LuaState, c_int) -> f64,
    tolstring: unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
}

impl TickApi {
    fn from_jit() -> Result<Self, String> {
        fn addr(name: &str) -> Result<usize, String> {
            dstjit_vm::resolve_api(name).ok_or_else(|| format!("JIT 缺少 Lua API {name}"))
        }
        unsafe { Self::from_addrs(&addr) }
    }

    fn from_game(db: &dstjit_sig::SignatureDb, base: u64) -> Result<Self, String> {
        fn addr(db: &dstjit_sig::SignatureDb, base: u64, name: &str) -> Result<usize, String> {
            let symbol = db
                .symbols
                .get(name)
                .ok_or_else(|| format!("签名库缺少 Lua API {name}"))?;
            let text = symbol.rva.trim();
            let hex = text
                .strip_prefix("0x")
                .or_else(|| text.strip_prefix("0X"))
                .ok_or_else(|| format!("{name}: 非法 rva {:?}", symbol.rva))?;
            let rva = u64::from_str_radix(&hex.replace('_', ""), 16)
                .map_err(|e| format!("{name}: 非法 rva {:?}: {e}", symbol.rva))?;
            let address = base
                .checked_add(rva)
                .ok_or_else(|| format!("{name}: base+rva 溢出"))?;
            usize::try_from(address).map_err(|_| format!("{name}: 地址超出 usize"))
        }
        unsafe { Self::from_addrs(&|name| addr(db, base, name)) }
    }

    /// # Safety
    /// `addr` 返回的地址必须指向目标进程内对应签名的 Lua C API。
    unsafe fn from_addrs(addr: &dyn Fn(&str) -> Result<usize, String>) -> Result<Self, String> {
        macro_rules! api {
            ($name:literal, $ty:ty) => {{
                let raw = addr($name)?;
                unsafe { std::mem::transmute::<usize, $ty>(raw) }
            }};
        }
        Ok(Self {
            gettop: api!("lua_gettop", unsafe extern "C" fn(LuaState) -> c_int),
            settop: api!("lua_settop", unsafe extern "C" fn(LuaState, c_int)),
            pushnumber: api!("lua_pushnumber", unsafe extern "C" fn(LuaState, f64)),
            pushcclosure: api!(
                "lua_pushcclosure",
                unsafe extern "C" fn(LuaState, LuaCFunction, c_int)
            ),
            setfield: api!(
                "lua_setfield",
                unsafe extern "C" fn(LuaState, c_int, *const c_char)
            ),
            loadbuffer: api!(
                "luaL_loadbuffer",
                unsafe extern "C" fn(LuaState, *const c_char, usize, *const c_char) -> c_int
            ),
            tonumber: api!("lua_tonumber", unsafe extern "C" fn(LuaState, c_int) -> f64),
            tolstring: api!(
                "lua_tolstring",
                unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char
            ),
        })
    }
}

struct Stats {
    n: usize,
    avg: f64,
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
}

struct Samples {
    all: Vec<f64>,
    window_start: usize,
}

struct TickCtx {
    api: TickApi,
    shard: String,
    trampoline: AtomicUsize,
    prepared: Mutex<HashSet<usize>>,
    patched: Mutex<HashSet<usize>>,
    calls: AtomicU64,
    hook_calls: AtomicU64,
    logged_error: AtomicBool,
    miss_logged: AtomicBool,
    first_sample_logged: AtomicBool,
    wraps: AtomicU64,
    last_wrap_at: AtomicU64,
    started_at: f64,
    samples: Mutex<Samples>,
}

static CTX: OnceLock<&'static TickCtx> = OnceLock::new();

thread_local! {
    static IN_PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 是否启用（只认 `DSTJIT_TICK_PROBE=1`，默认关闭）。
pub fn enabled() -> bool {
    std::env::var(ENV)
        .map(|value| value == "1")
        .unwrap_or(false)
}

/// 在注入链里调用；未启用时立即返回，不装钩、不碰 Lua。
pub fn install_if_enabled(exe: &Path, config: &Config, jit_live: bool, verify_ok: bool) {
    if !enabled() {
        return;
    }
    match install(exe, config, jit_live, verify_ok) {
        Ok(line) => logging::append_line("INFO", &line),
        Err(e) => logging::append_line("ERROR", &format!("tick-probe: {e}")),
    }
}

fn install(exe: &Path, config: &Config, jit_live: bool, verify_ok: bool) -> Result<String, String> {
    let (api, target) = if jit_live {
        let api = TickApi::from_jit()?;
        let pcall = dstjit_vm::resolve_api("lua_pcall")
            .ok_or_else(|| "JIT 缺少 Lua API lua_pcall".to_string())?;
        (api, pcall)
    } else {
        if !verify_ok {
            return Err("game 模式签名自检未通过，拒绝在未校验地址上装钩".into());
        }
        let signatures = config
            .signatures
            .as_deref()
            .ok_or_else(|| "game 模式没有 signatures 路径".to_string())?;
        let db = dstjit_sig::SignatureDb::load_frozen(signatures)
            .map_err(|e| format!("加载签名库 {} 失败: {e}", signatures.display()))?;
        let base = crate::vm_wire::module_base(exe)
            .ok_or_else(|| format!("找不到模块基址: {}", exe.display()))?;
        let api = TickApi::from_game(&db, base)?;
        let target = resolve_game_target(&db, base, "lua_pcall")?;
        (api, target)
    };

    let ctx: &'static TickCtx = Box::leak(Box::new(TickCtx {
        api,
        shard: logging::shard_name().unwrap_or_else(|| logging::role().to_string()),
        trampoline: AtomicUsize::new(0),
        prepared: Mutex::new(HashSet::new()),
        patched: Mutex::new(HashSet::new()),
        calls: AtomicU64::new(0),
        hook_calls: AtomicU64::new(0),
        logged_error: AtomicBool::new(false),
        miss_logged: AtomicBool::new(false),
        first_sample_logged: AtomicBool::new(false),
        wraps: AtomicU64::new(0),
        last_wrap_at: AtomicU64::new(0),
        started_at: monotonic_secs(),
        samples: Mutex::new(Samples {
            all: Vec::with_capacity(WINDOW * 2),
            window_start: 0,
        }),
    }));
    CTX.set(ctx)
        .map_err(|_| "tick-probe 已经安装过".to_string())?;

    let installed = dstjit_hook::install(target, lua_pcall_hook as *const () as usize)
        .map_err(|e| format!("hook lua_pcall at 0x{target:x} 失败: {e}"))?;
    let trampoline = installed.trampoline;
    ctx.trampoline.store(trampoline, Ordering::Release);
    // 钩子活到进程结束；trampoline 页与 relay 槽不能释放。
    std::mem::forget(installed);
    let _ = unsafe { libc::atexit(stats_at_exit) };

    Ok(format!(
        "tick-probe: enabled vm={} target=0x{target:x} trampoline=0x{trampoline:x} window={WINDOW}",
        if jit_live { "jit" } else { "game" }
    ))
}

fn resolve_game_target(
    db: &dstjit_sig::SignatureDb,
    base: u64,
    name: &str,
) -> Result<usize, String> {
    let symbol = db
        .symbols
        .get(name)
        .ok_or_else(|| format!("签名库缺少 {name}"))?;
    let text = symbol.rva.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .ok_or_else(|| format!("{name}: 非法 rva {:?}", symbol.rva))?;
    let rva = u64::from_str_radix(&hex.replace('_', ""), 16)
        .map_err(|e| format!("{name}: 非法 rva {:?}: {e}", symbol.rva))?;
    let address = base
        .checked_add(rva)
        .ok_or_else(|| format!("{name}: base+rva 溢出"))?;
    usize::try_from(address).map_err(|_| format!("{name}: 地址超出 usize"))
}

/// # Safety
/// 由 5 字节钩子调用，参数与 `lua_pcall` 完全一致。
unsafe extern "C" fn lua_pcall_hook(
    l: LuaState,
    nargs: c_int,
    nresults: c_int,
    errfunc: c_int,
) -> c_int {
    let Some(ctx) = CTX.get().copied() else {
        return 0;
    };
    if ctx.hook_calls.fetch_add(1, Ordering::Relaxed) == 0 {
        logging::append_line(
            "INFO",
            &format!("tick-probe: first lua_pcall hook state=0x{:x}", l as usize),
        );
    }
    let mut trampoline = ctx.trampoline.load(Ordering::Acquire);
    let mut spins = 0u32;
    while trampoline == 0 {
        std::hint::spin_loop();
        trampoline = ctx.trampoline.load(Ordering::Acquire);
        spins += 1;
        if spins > 50_000_000 {
            return 0;
        }
    }
    let original: unsafe extern "C" fn(LuaState, c_int, c_int, c_int) -> c_int =
        unsafe { std::mem::transmute(trampoline) };

    // 注入自己的 Lua 代码期间不递归尝试注入。
    if !IN_PROBE.with(|flag| flag.get()) {
        maybe_inject(ctx, l);
    }
    let rc = unsafe { original(l, nargs, nresults, errfunc) };
    if !IN_PROBE.with(|flag| flag.get()) {
        maybe_inject(ctx, l);
    }
    rc
}

fn maybe_inject(ctx: &'static TickCtx, l: LuaState) {
    if IN_PROBE.with(|flag| flag.get()) {
        return;
    }
    let now = monotonic_secs();
    let wraps = ctx.wraps.load(Ordering::Acquire);
    if now - ctx.started_at > 120.0 || wraps >= 2 {
        return;
    }
    if wraps >= 1 {
        let last = f64::from_bits(ctx.last_wrap_at.load(Ordering::Acquire));
        if last > 0.0 && now - last > 30.0 {
            return;
        }
    }
    if ctx.patched.lock().contains(&(l as usize)) {
        return;
    }
    // 启动期 pcall 很密集，每 4 次尝试一次即可；成功前最多多等几帧。
    let call = ctx.calls.fetch_add(1, Ordering::Relaxed) + 1;
    if call % 4 != 0 {
        return;
    }
    IN_PROBE.with(|flag| flag.set(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        inject_chunk(ctx, l)
    }));
    IN_PROBE.with(|flag| flag.set(false));
    match result {
        Ok(Ok(status @ (3 | 4 | 6 | 7))) => {
            ctx.patched.lock().insert(l as usize);
            if status == 3 {
                ctx.wraps.fetch_add(1, Ordering::AcqRel);
                ctx.last_wrap_at
                    .store(monotonic_secs().to_bits(), Ordering::Release);
            }
            logging::append_line(
                "INFO",
                &format!(
                    "tick-probe: tick entry wrapped status={status} state=0x{:x}",
                    l as usize
                ),
            );
        }
        Ok(Ok(status)) => {
            if !ctx.miss_logged.swap(true, Ordering::AcqRel) {
                logging::append_line(
                    "INFO",
                    &format!(
                        "tick-probe: probe status={status} state=0x{:x} (0=nil,1=not-table,2=no-Update)",
                        l as usize
                    ),
                );
            }
        }
        Ok(Err(e)) => log_once(ctx, &e),
        Err(_) => log_once(ctx, "注入 Lua 时 panic"),
    }
}

fn log_once(ctx: &TickCtx, message: &str) {
    if !ctx.logged_error.swap(true, Ordering::AcqRel) {
        logging::append_line("ERROR", &format!("tick-probe: {message}"));
    }
}

fn prepare_state(ctx: &TickCtx, l: LuaState) {
    let mut prepared = ctx.prepared.lock();
    if !prepared.insert(l as usize) {
        return;
    }
    unsafe {
        let api = &ctx.api;
        let top = (api.gettop)(l);
        (api.pushcclosure)(l, tick_now, 0);
        (api.setfield)(l, LUA_GLOBALSINDEX, c"dstjit_tick_now".as_ptr());
        (api.pushcclosure)(l, tick_sample, 0);
        (api.setfield)(l, LUA_GLOBALSINDEX, c"dstjit_tick_sample".as_ptr());
        (api.settop)(l, top);
    }
}

/// # Safety
/// `l` 必须是本进程仍然存活的 Lua state。
unsafe fn inject_chunk(ctx: &TickCtx, l: LuaState) -> Result<u32, String> {
    prepare_state(ctx, l);
    let api = &ctx.api;
    let top = unsafe { (api.gettop)(l) };
    let rc = unsafe {
        (api.loadbuffer)(
            l,
            CHUNK.as_ptr().cast::<c_char>(),
            CHUNK.len(),
            CHUNK_NAME.as_ptr().cast::<c_char>(),
        )
    };
    if rc != 0 {
        let message = unsafe { error_text(api, l) };
        unsafe { (api.settop)(l, top) };
        return Err(format!("加载注入 chunk 失败: {message}"));
    }
    let trampoline = ctx.trampoline.load(Ordering::Acquire);
    if trampoline == 0 {
        unsafe { (api.settop)(l, top) };
        return Err("trampoline 尚未发布".into());
    }
    let pcall: unsafe extern "C" fn(LuaState, c_int, c_int, c_int) -> c_int =
        unsafe { std::mem::transmute(trampoline) };
    let rc = unsafe { pcall(l, 0, 1, 0) };
    if rc != 0 {
        let message = unsafe { error_text(api, l) };
        unsafe { (api.settop)(l, top) };
        return Err(format!("执行注入 chunk 失败: {message}"));
    }
    let status = unsafe { (api.tonumber)(l, -1) };
    unsafe { (api.settop)(l, top) };
    Ok(status.max(0.0) as u32)
}

unsafe fn error_text(api: &TickApi, l: LuaState) -> String {
    let mut len = 0usize;
    let ptr = unsafe { (api.tolstring)(l, -1, &mut len) };
    if ptr.is_null() {
        return "<non-string error>".into();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe extern "C" fn tick_now(l: LuaState) -> c_int {
    let Some(ctx) = CTX.get().copied() else {
        return 0;
    };
    unsafe { (ctx.api.pushnumber)(l, monotonic_secs()) };
    1
}

unsafe extern "C" fn tick_sample(l: LuaState) -> c_int {
    let Some(ctx) = CTX.get().copied() else {
        return 0;
    };
    let secs = unsafe { (ctx.api.tonumber)(l, -1) };
    record(ctx, secs);
    0
}

fn record(ctx: &TickCtx, secs: f64) {
    if !secs.is_finite() || secs < 0.0 {
        return;
    }
    let ms = secs * 1000.0;
    if !ctx.first_sample_logged.swap(true, Ordering::AcqRel) {
        logging::append_line("INFO", &format!("tick-probe: first sample {ms:.3} ms"));
    }
    let mut samples = ctx.samples.lock();
    samples.all.push(ms);
    if samples.all.len() - samples.window_start < WINDOW {
        return;
    }
    let start = samples.window_start;
    let end = samples.all.len();
    let window = stats_from_slice(&samples.all[start..end]);
    samples.window_start = end;
    drop(samples);
    if let Some(stats) = window {
        log_stats(ctx, "DSTJIT_TICK", &stats);
    }
}

extern "C" fn stats_at_exit() {
    let Some(ctx) = CTX.get().copied() else {
        return;
    };
    let stats = {
        let samples = ctx.samples.lock();
        if samples.all.is_empty() {
            None
        } else {
            stats_from_slice(&samples.all)
        }
    };
    if let Some(stats) = stats {
        log_stats(ctx, "DSTJIT_TICK_TOTAL", &stats);
    }
}

fn log_stats(ctx: &TickCtx, tag: &str, stats: &Stats) {
    logging::append_line(
        "INFO",
        &format!(
            "{tag} shard={} n={} avg={:.3} p50={:.3} p95={:.3} p99={:.3} max={:.3}",
            ctx.shard, stats.n, stats.avg, stats.p50, stats.p95, stats.p99, stats.max
        ),
    );
}

fn stats_from_slice(samples: &[f64]) -> Option<Stats> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let sum: f64 = sorted.iter().sum();
    Some(Stats {
        n: sorted.len(),
        avg: sum / sorted.len() as f64,
        p50: percentile(&sorted, 0.50),
        p95: percentile(&sorted, 0.95),
        p99: percentile(&sorted, 0.99),
        max: sorted[sorted.len() - 1],
    })
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    let rank = (p * n as f64).ceil() as usize;
    sorted[rank.clamp(1, n) - 1]
}

fn monotonic_secs() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: CLOCK_MONOTONIC 与合法 timespec 指针。
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 / 1_000_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_nearest_rank() {
        let samples: Vec<f64> = (1..=100).map(|v| v as f64).collect();
        let stats = stats_from_slice(&samples).unwrap();
        assert_eq!(stats.n, 100);
        assert_eq!(stats.avg, 50.5);
        assert_eq!(stats.p50, 50.0);
        assert_eq!(stats.p95, 95.0);
        assert_eq!(stats.p99, 99.0);
        assert_eq!(stats.max, 100.0);
    }

    #[test]
    fn empty_or_single() {
        assert!(stats_from_slice(&[]).is_none());
        let stats = stats_from_slice(&[2.0]).unwrap();
        assert_eq!(stats.p50, 2.0);
        assert_eq!(stats.p99, 2.0);
    }
}
