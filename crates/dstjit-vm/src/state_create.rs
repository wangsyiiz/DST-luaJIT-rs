//! VM 选择与 state 创建分流（启动二选一，不热切换）。
//!
//! - `lua_vm_type=jit` 且未禁用：dlopen LuaJIT，解析 API 表，走
//!   `luaL_newstate()` + `luaL_openlibs()`；
//! - `lua_vm_type=game` 或 `disable_jit_when_server=true`：走 anchor 缓存的
//!   `native_new_state`（trampoline）；
//! - 两条路都经过 [`create_state_for_current_vm`] / C 导出
//!   `CreateStateForCurrentVm`。
//!
//! JIT 初始化/建 state 失败时写一行 ERROR 并整体回退到 game；game 再失败返回
//! NULL，绝不半初始化。

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use libloading::Library;

use crate::anchor::{self, LuaNewStateFn};
use crate::puc_dump::{VmHandle, install_with_vm};
use crate::seams::LuaApiTable;
use crate::state::VmKind;

/// Lua 分配器签名（与 `lua_newstate` 一致）。
pub type LuaAlloc = unsafe extern "C" fn(
    ud: *mut c_void,
    ptr: *mut c_void,
    osize: usize,
    nsize: usize,
) -> *mut c_void;

/// 不透明 `lua_State*`。
pub type LuaState = *mut c_void;

const LUA_GLOBALSINDEX: c_int = -10002;

const REQUIRED_SYMBOLS: &[&str] = &[
    "lua_newstate",
    "luaL_newstate",
    "luaL_loadbuffer",
    "luaL_openlibs",
    "lua_close",
    "lua_gettop",
    "lua_settop",
    "lua_getfield",
    "lua_tolstring",
    "lua_pcall",
];

/// 在打开标准库后把 LuaJIT 专属表面从共享全局/包表里拿掉，让 DST 与 mod
/// 看到的运行时和 PUC Lua 5.1 一致（参考 DontStarveLuaJIT2 `luajit_surface.lua`）。
/// 只保留 `bit`（DST 引擎会用到）。`jit` 表通过 LuaJIT C API 直接控制，不需要
/// 在 Lua 里保留引用。
const COMPAT_SURFACE_LUA: &str = r#"
local G = _G
local pkg = package
local function clear_map(map, names)
  if type(map) ~= "table" then return end
  for i = 1, #names do rawset(map, names[i], nil) end
end
local names = {
  "jit", "jit.opt", "jit.util", "jit.profile",
  "ffi", "table.new", "table.clear", "table.clone",
  "string.buffer", "memprof",
}
if type(pkg) == "table" then
  -- DST's PUC Lua is built with an empty LUA_CPATH_DEFAULT; LuaJIT ships a
  -- default "./?.so;..." cpath which is both a fingerprint and a way to
  -- reload C modules. Match PUC.
  rawset(pkg, "cpath", "")
  clear_map(pkg.loaded, names)
  clear_map(pkg.preload, names)
  if type(debug) == "table" and type(debug.getregistry) == "function" then
    local ok, reg = pcall(debug.getregistry)
    if ok and type(reg) == "table" then
      clear_map(rawget(reg, "_LOADED"), names)
      clear_map(rawget(reg, "_PRELOAD"), names)
    end
  end
  local real_loadlib = rawget(pkg, "loadlib")
  if type(real_loadlib) == "function" then
    rawset(pkg, "loadlib", function(path, init)
      if type(init) == "string" and (
        init == "luaopen_ffi" or init == "luaopen_bit" or init == "luaopen_jit"
        or init == "luaopen_memprof" or init == "luaopen_string_buffer"
        or init == "luaopen_string" or init == "luaopen_table" or init == "luaopen_debug"
        or init:sub(1, 12) == "luaopen_jit_"
      ) then
        return nil, "module 'LuaJIT extension' not found"
      end
      return real_loadlib(path, init)
    end)
  end
end
if type(G.debug) == "table" then
  rawset(G.debug, "upvalueid", nil)
  rawset(G.debug, "upvaluejoin", nil)
end
if type(G.table) == "table" then
  rawset(G.table, "new", nil)
  rawset(G.table, "clear", nil)
  rawset(G.table, "clone", nil)
end
if type(G.string) == "table" then
  rawset(G.string, "buffer", nil)
end
rawset(G, "jit", nil)
return true
"#;

type LuaLLoadBuffer =
    unsafe extern "C" fn(LuaState, *const c_char, usize, *const c_char) -> c_int;
type LuaPcallFn = unsafe extern "C" fn(LuaState, c_int, c_int, c_int) -> c_int;

/// 构造态 scrub 需要的最小 API 子集（Copy，可在释放 runtime 锁后调用）。
#[derive(Clone, Copy)]
struct SurfaceApi {
    loadbuffer: LuaLLoadBuffer,
    pcall: LuaPcallFn,
    gettop: unsafe extern "C" fn(LuaState) -> c_int,
    settop: unsafe extern "C" fn(LuaState, c_int),
    tolstring: unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
}

fn fn_at<T: Copy>(symbols: &HashMap<String, usize>, name: &str) -> Option<T> {
    let addr = *symbols.get(name)?;
    if addr == 0 {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy::<usize, T>(&addr) })
}

unsafe fn scrub_surface(state: LuaState, api: &SurfaceApi) -> Result<(), String> {
    let top = unsafe { (api.gettop)(state) };
    let chunk = COMPAT_SURFACE_LUA.as_bytes();
    let name = c"=dstjit.lua51compat";
    let status = unsafe {
        (api.loadbuffer)(
            state,
            chunk.as_ptr().cast::<c_char>(),
            chunk.len(),
            name.as_ptr(),
        )
    };
    if status != 0 {
        let err = unsafe { take_error(state, api) };
        unsafe { (api.settop)(state, top) };
        return Err(format!("compile failed: {err}"));
    }
    let status = unsafe { (api.pcall)(state, 0, 0, 0) };
    if status != 0 {
        let err = unsafe { take_error(state, api) };
        unsafe { (api.settop)(state, top) };
        return Err(format!("exec failed: {err}"));
    }
    unsafe { (api.settop)(state, top) };
    Ok(())
}

unsafe fn take_error(state: LuaState, api: &SurfaceApi) -> String {
    let mut len = 0usize;
    let ptr = unsafe { (api.tolstring)(state, -1, &mut len) };
    if ptr.is_null() {
        return "<non-string error>".into();
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// 启动时的 VM 选择输入。
#[derive(Debug, Clone)]
pub struct VmConfig {
    pub lua_vm_type: VmKind,
    pub disable_jit_when_server: bool,
    pub libluajit_path: PathBuf,
    /// 签名库里 resolved 的 Lua API 名字（用于解析我方 API 表）。
    pub api_names: Vec<String>,
}

impl VmConfig {
    /// 从共享配置类型构造；`disable_jit_when_server` 保持原样，由
    /// [`VmConfig::effective_kind`] 决定最终走哪条路。
    pub fn from_common(
        lua_vm_type: dstjit_common::GameLuaType,
        disable_jit_when_server: bool,
        libluajit_path: PathBuf,
        api_names: Vec<String>,
    ) -> Self {
        Self {
            lua_vm_type: lua_vm_type.into(),
            disable_jit_when_server,
            libluajit_path,
            api_names,
        }
    }

    /// `disable_jit_when_server` 优先于 `lua_vm_type`。
    pub fn effective_kind(&self) -> VmKind {
        if self.disable_jit_when_server {
            VmKind::Game
        } else {
            self.lua_vm_type
        }
    }

    /// 默认同目录 `libluajit-p3.so`。
    pub fn default_lib_path() -> PathBuf {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("libluajit-p3.so")))
            .unwrap_or_else(|| PathBuf::from("libluajit-p3.so"))
    }
}

/// 初始化结果，供日志/报告/测试使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmInitOutcome {
    pub kind: VmKind,
    pub fallback: Option<String>,
    pub fingerprint: Option<usize>,
    pub jit_symbols: usize,
}

#[allow(non_snake_case)]
struct JitApi {
    library: Library,
    symbols: HashMap<String, usize>,
    luaL_newstate: unsafe extern "C" fn() -> LuaState,
    luaL_openlibs: unsafe extern "C" fn(LuaState),
    lua_close: unsafe extern "C" fn(LuaState),
    lua_gettop: unsafe extern "C" fn(LuaState) -> c_int,
    lua_settop: unsafe extern "C" fn(LuaState, c_int),
    lua_getfield: unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int,
    lua_tolstring: unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
}

impl JitApi {
    fn load(path: &Path, api_names: &[String]) -> Result<Self, String> {
        let library =
            unsafe { Library::new(path) }.map_err(|e| format!("dlopen {}: {e}", path.display()))?;

        let mut symbols = HashMap::new();
        for name in REQUIRED_SYMBOLS {
            let ptr =
                symbol_addr(&library, name).ok_or_else(|| format!("missing symbol {name}"))?;
            symbols.insert((*name).to_string(), ptr);
        }

        // 签名库里 resolved 的名字：库里没有的（内部函数）跳过，不阻止 JIT。
        for name in api_names {
            if !crate::lua_api::is_lua_api_name(name) || symbols.contains_key(name) {
                continue;
            }
            if let Some(ptr) = symbol_addr(&library, name) {
                symbols.insert(name.clone(), ptr);
            }
        }
        // 非 `lua_` 前缀、但宿主需要直调的 LuaJIT 导出：
        // - luaJIT_setmode：给加密模组 chunk 设 PROTO_NOJIT；
        // - lua_type：确认返回值是函数（可由 api_names 带入，这里兜底）。
        for extra in ["luaJIT_setmode", "lua_type"] {
            if !symbols.contains_key(extra)
                && let Some(ptr) = symbol_addr(&library, extra)
            {
                symbols.insert(extra.to_string(), ptr);
            }
        }

        let addr = |name: &str| -> Result<usize, String> {
            symbols
                .get(name)
                .copied()
                .ok_or_else(|| format!("missing required symbol {name}"))
        };
        // 库句柄故意不 dlclose：state 存活期间代码必须一直映射。
        Ok(Self {
            library,
            luaL_newstate: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn() -> LuaState>(addr(
                    "luaL_newstate",
                )?)
            },
            luaL_openlibs: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState)>(addr("luaL_openlibs")?)
            },
            lua_close: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState)>(addr("lua_close")?)
            },
            lua_gettop: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState) -> c_int>(addr(
                    "lua_gettop",
                )?)
            },
            lua_settop: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState, c_int)>(addr(
                    "lua_settop",
                )?)
            },
            lua_getfield: unsafe {
                std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int,
                >(addr("lua_getfield")?)
            },
            lua_tolstring: unsafe {
                std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
                >(addr("lua_tolstring")?)
            },
            symbols,
        })
    }

    fn create_state(&self) -> Result<LuaState, String> {
        let state = unsafe { (self.luaL_newstate)() };
        if state.is_null() {
            return Err("luaL_newstate returned NULL".into());
        }
        unsafe { (self.luaL_openlibs)(state) };
        if let Err(e) = self.scrub_surface(state) {
            unsafe { (self.lua_close)(state) };
            return Err(format!("lua51 compat surface: {e}"));
        }
        Ok(state)
    }

    fn surface_api(&self) -> Option<SurfaceApi> {
        Some(SurfaceApi {
            loadbuffer: fn_at(&self.symbols, "luaL_loadbuffer")?,
            pcall: fn_at(&self.symbols, "lua_pcall")?,
            gettop: self.lua_gettop,
            settop: self.lua_settop,
            tolstring: self.lua_tolstring,
        })
    }

    fn scrub_surface(&self, state: LuaState) -> Result<(), String> {
        let api = self
            .surface_api()
            .ok_or_else(|| "luaL_loadbuffer/lua_pcall symbols missing".to_string())?;
        unsafe { scrub_surface(state, &api) }
    }

    fn fingerprint(&self) -> usize {
        self.luaL_newstate as usize
    }

    fn symbol_count(&self) -> usize {
        self.symbols.len()
    }

    fn library(&self) -> &Library {
        &self.library
    }
}

fn symbol_addr(library: &Library, name: &str) -> Option<usize> {
    let cname = CString::new(name).ok()?;
    let sym = unsafe { library.get::<unsafe extern "C" fn()>(cname.as_bytes_with_nul()) }.ok()?;
    Some(*sym as *const () as usize)
}

impl LuaApiTable for JitApi {
    fn resolve(&self, name: &str) -> Option<usize> {
        self.symbols.get(name).copied()
    }
}

struct VmRuntime {
    kind: VmKind,
    jit: Option<JitApi>,
    game: Option<LuaNewStateFn>,
    fallback: Option<String>,
    /// LuaJIT states whose P1b host must live until close. `None` = LuaJIT
    /// state created while the dump bridge was explicitly disabled.
    states: HashMap<usize, Option<VmHandle>>,
    /// Original game `lua_close` trampoline (set when hooks are installed).
    native_lua_close: Option<unsafe extern "C" fn(LuaState)>,
}

static RUNTIME: OnceLock<Mutex<VmRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<VmRuntime> {
    RUNTIME.get_or_init(|| {
        Mutex::new(VmRuntime {
            kind: VmKind::Game,
            jit: None,
            game: None,
            fallback: None,
            states: HashMap::new(),
            native_lua_close: None,
        })
    })
}

fn lock_runtime() -> MutexGuard<'static, VmRuntime> {
    runtime().lock().unwrap_or_else(|e| e.into_inner())
}

/// 启动时调用一次：选择 VM；JIT 初始化失败则日志 ERROR + 回退 game。
pub fn init(config: VmConfig) -> VmInitOutcome {
    let effective = config.effective_kind();
    let game = anchor::native_new_state();
    let mut kind = effective;
    let mut jit = None;
    let mut fallback = None;

    if effective == VmKind::Jit {
        match JitApi::load(&config.libluajit_path, &config.api_names) {
            Ok(api) => {
                log::info!(
                    "vm: mode=jit lib={} symbols={} fingerprint=0x{:x}",
                    config.libluajit_path.display(),
                    api.symbol_count(),
                    api.fingerprint()
                );
                jit = Some(api);
            }
            Err(e) => {
                log::error!("vm: jit unavailable: {e}; falling back to game");
                fallback = Some(e);
                kind = VmKind::Game;
            }
        }
    } else if config.disable_jit_when_server {
        log::info!(
            "vm: mode=game disable_jit_when_server=true native_new_state={:?}",
            game.map(|f| f as usize)
        );
    } else {
        log::info!(
            "vm: mode=game native_new_state={:?}",
            game.map(|f| f as usize)
        );
    }

    let fingerprint = match kind {
        VmKind::Jit => jit.as_ref().map(|api| api.fingerprint()),
        VmKind::Game => game.map(|f| f as usize),
    };
    let jit_symbols = jit.as_ref().map(|api| api.symbol_count()).unwrap_or(0);

    {
        let mut rt = lock_runtime();
        *rt = VmRuntime {
            kind,
            jit,
            game,
            fallback: fallback.clone(),
            states: HashMap::new(),
            native_lua_close: None,
        };
    }

    VmInitOutcome {
        kind,
        fallback,
        fingerprint,
        jit_symbols,
    }
}

/// 同一个入口：JIT 走 `luaL_newstate`，game 走缓存 trampoline。
///
/// # Safety
/// `alloc`/`ud` 会原样传给 `lua_newstate`；调用方必须保证它们符合 Lua C API 合约。
pub unsafe fn create_state_for_current_vm(alloc: Option<LuaAlloc>, ud: *mut c_void) -> LuaState {
    let attempt = {
        let rt = lock_runtime();
        if rt.kind != VmKind::Jit {
            JitAttempt::NotSelected
        } else {
            match rt.jit.as_ref() {
                None => JitAttempt::Failed("jit selected but api table missing".into()),
                Some(api) => match api.create_state() {
                    Ok(state) => {
                        if bridge_disabled() {
                            log::warn!("vm: puc dump bridge disabled by DSTJIT_DISABLE_PUC_DUMP");
                            JitAttempt::NoBridge(state)
                        } else {
                            match unsafe { VmHandle::new(api.library(), state) } {
                                Ok(vm) => match install_with_vm(&vm) {
                                    Ok(()) => {
                                        log::info!(
                                            "vm: puc dump bridge installed state=0x{:x}",
                                            state as usize
                                        );
                                        JitAttempt::Ready(state, vm)
                                    }
                                    Err(e) => {
                                        log::error!(
                                            "vm: puc dump install failed: {e}; falling back to game"
                                        );
                                        vm.clear_puc_dump();
                                        unsafe { (api.lua_close)(state) };
                                        JitAttempt::Failed(e.to_string())
                                    }
                                },
                                Err(e) => {
                                    log::error!(
                                        "vm: puc dump handle failed: {e}; falling back to game"
                                    );
                                    unsafe { (api.lua_close)(state) };
                                    JitAttempt::Failed(e.to_string())
                                }
                            }
                        }
                    }
                    Err(e) => JitAttempt::Failed(e),
                },
            }
        }
    };

    match attempt {
        JitAttempt::NotSelected => {}
        JitAttempt::NoBridge(state) => {
            unsafe { arm_abi_sentinel(state) };
            lock_runtime().states.insert(state as usize, None);
            return state;
        }
        JitAttempt::Ready(state, vm) => {
            unsafe { arm_abi_sentinel(state) };
            lock_runtime().states.insert(state as usize, Some(vm));
            return state;
        }
        JitAttempt::Failed(e) => {
            log::error!("vm: jit create_state failed: {e}; falling back to game");
            let mut rt = lock_runtime();
            rt.fallback = Some(e);
            rt.kind = VmKind::Game;
        }
    }

    let rt = lock_runtime();

    let native = rt.game.or_else(anchor::native_new_state);
    let Some(native) = native else {
        log::error!("vm: game state creation failed: native_new_state missing");
        return std::ptr::null_mut();
    };
    let state = unsafe { native(alloc, ud) };
    if state.is_null() {
        log::error!("vm: game state creation failed: native_new_state returned NULL");
    }
    state
}

enum JitAttempt {
    NotSelected,
    NoBridge(LuaState),
    Ready(LuaState, VmHandle),
    Failed(String),
}

/// LuaJIT 2.1 `lua_State` 的 `gclist` 偏移；PUC 5.1 在同一个位置放 `base`。
const LUAJIT_GCLIST_OFFSET: usize = 0x18;

/// `DSTJIT_ABI_SENTINEL=1`：把每个 **JIT state** 的 `[L+0x18]` 写成
/// 不可解引用哨兵 `0x1`。引擎若仍按 PUC 布局解引用 `base`，会立刻在
/// 调用点 SIGSEGV，而不是在更深层读到垃圾后随机崩。
///
/// 只对 LuaJIT state 生效：game state 的 `+0x18` 是真 `base`，写坏会
/// 直接毁掉 PUC state。默认关闭。
pub fn abi_sentinel_enabled() -> bool {
    std::env::var_os("DSTJIT_ABI_SENTINEL").is_some()
}

unsafe fn arm_abi_sentinel(state: LuaState) {
    if !abi_sentinel_enabled() || state.is_null() {
        return;
    }
    unsafe { write_abi_sentinel(state.cast::<u8>().add(LUAJIT_GCLIST_OFFSET).cast()) };
    eprintln!(
        "[dstjit] abi-sentinel armed state=0x{:x} [L+0x{LUAJIT_GCLIST_OFFSET:x}]=0x1",
        state as usize
    );
    log::warn!(
        "abi-sentinel: armed state=0x{:x} [L+0x{LUAJIT_GCLIST_OFFSET:x}]=0x1",
        state as usize
    );
}

unsafe fn write_abi_sentinel(slot: *mut usize) {
    unsafe { std::ptr::write_volatile(slot, 1usize) };
}

fn bridge_disabled() -> bool {
    std::env::var_os("DSTJIT_DISABLE_PUC_DUMP").is_some()
}

/// 运行期把 VM 强制切回 game（例如 API 钩装失败时）。已装的 JIT 库保留，
/// 但 anchor 之后返回原生 PUC state。
pub fn force_game(reason: impl Into<String>) {
    let mut rt = lock_runtime();
    rt.kind = VmKind::Game;
    rt.fallback = Some(reason.into());
}

/// 由宿主在装好钩子后登记原游戏 `lua_close` 的 trampoline，供“中途回退
/// 到 game 的 state”关闭时使用。
pub fn set_native_lua_close(addr: usize) {
    if addr == 0 {
        lock_runtime().native_lua_close = None;
        return;
    }
    let f: unsafe extern "C" fn(LuaState) = unsafe { std::mem::transmute(addr) };
    lock_runtime().native_lua_close = Some(f);
}

/// `core.vm.execution_error` 的 VM 侧落点状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecErrorSlotStatus {
    /// VM 导出两个槽，已把引擎地址写进去。
    Published { flag: usize, buffer: usize },
    /// 当前 LuaJIT 没有 `extern_error_message_buffer` /
    /// `extern_had_execution_error` 导出（stock LuaJIT 无 Klei trio）。
    MissingExports,
}

/// 把引擎的 execution-error 存储地址发布到 LuaJIT 的两个全局指针。
///
/// 上游契约：`extern_error_message_buffer` 是 `char*` 变量（符号地址是
/// `char**`），`extern_had_execution_error` 是 `const char**` 变量（符号
/// 地址是 `const char***`）。宿主把引擎的 buffer/flag 地址写进这两个变量。
///
/// stock LuaJIT 没有这两个导出，也没有 `lua_setexecutionerror` /
/// `getexecutionerror` / `clearexecutionerror`；此时返回
/// [`ExecErrorSlotStatus::MissingExports`]，写穿保持关闭（不猜地址）。
pub fn publish_execution_error_storage(
    flag: usize,
    buffer: usize,
) -> Result<ExecErrorSlotStatus, String> {
    use std::ffi::c_char;

    if flag == 0 || buffer == 0 {
        return Err("execution-error flag/buffer 地址为 0".into());
    }
    let rt = lock_runtime();
    let Some(api) = rt.jit.as_ref() else {
        return Err("jit api table missing".into());
    };
    let lib = api.library();
    let Ok(buffer_sym) = (unsafe { lib.get::<*mut c_char>(b"extern_error_message_buffer\0") })
    else {
        return Ok(ExecErrorSlotStatus::MissingExports);
    };
    let Some(buffer_addr) = (unsafe { buffer_sym.try_as_raw_ptr() }) else {
        return Ok(ExecErrorSlotStatus::MissingExports);
    };
    let Ok(flag_sym) = (unsafe { lib.get::<*mut *const c_char>(b"extern_had_execution_error\0") })
    else {
        return Ok(ExecErrorSlotStatus::MissingExports);
    };
    let Some(flag_addr) = (unsafe { flag_sym.try_as_raw_ptr() }) else {
        return Ok(ExecErrorSlotStatus::MissingExports);
    };

    let buffer_var = buffer_addr.cast::<*mut c_char>();
    let flag_var = flag_addr.cast::<*mut *const c_char>();
    unsafe {
        std::ptr::write_volatile(buffer_var, buffer as *mut c_char);
        std::ptr::write_volatile(flag_var, flag as *mut *const c_char);
    }
    Ok(ExecErrorSlotStatus::Published { flag, buffer })
}

#[cfg(test)]
fn read_execution_error_storage_for_test() -> Option<(usize, usize, usize, usize)> {
    use std::ffi::c_char;
    let rt = lock_runtime();
    let api = rt.jit.as_ref()?;
    let lib = api.library();
    let buffer = unsafe { lib.get::<*mut c_char>(b"extern_error_message_buffer\0") }.ok()?;
    let buffer_addr = unsafe { buffer.try_as_raw_ptr() }? as usize;
    let buffer_val = unsafe { std::ptr::read_volatile(buffer_addr as *const *mut c_char) } as usize;
    let flag = unsafe { lib.get::<*mut *const c_char>(b"extern_had_execution_error\0") }.ok()?;
    let flag_addr = unsafe { flag.try_as_raw_ptr() }? as usize;
    let flag_val =
        unsafe { std::ptr::read_volatile(flag_addr as *const *mut *const c_char) } as usize;
    Some((flag_addr, flag_val, buffer_addr, buffer_val))
}

/// C ABI 入口，名字与上游一致。
///
/// # Safety
/// `alloc`/`ud` 必须满足 Lua `lua_Alloc` 合约；它由 anchor 钩子从游戏侧直接调用。
#[allow(non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CreateStateForCurrentVm(
    alloc: Option<LuaAlloc>,
    ud: *mut c_void,
) -> LuaState {
    unsafe { create_state_for_current_vm(alloc, ud) }
}

/// 引擎侧 `luaL_openlibs` 的替换入口（JIT 模式）：先走 LuaJIT 的
/// `luaL_openlibs`，再把 LuaJIT 专属表面从共享全局/包表里拿掉。
///
/// 引擎可能在 `lua_newstate` 之后自己再调一次 `luaL_openlibs`，这一步会
/// 重新注册 `jit`；只做 state 创建时的 scrub 会被它撤销，所以这里必须再
/// scrub 一次（幂等）。
///
/// # Safety
/// `state` 必须是本进程里一个仍存活的 `lua_State*`。
#[allow(non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn OpenLibsForCurrentVm(state: LuaState) {
    if state.is_null() {
        return;
    }
    let (openlibs, surface) = {
        let rt = lock_runtime();
        match rt.jit.as_ref() {
            Some(api) => (Some(api.luaL_openlibs), api.surface_api()),
            None => (None, None),
        }
    };
    let Some(openlibs) = openlibs else {
        log::error!("vm: luaL_openlibs hook called without JIT api; ignored");
        return;
    };
    unsafe { openlibs(state) };
    match surface {
        Some(api) => {
            if let Err(e) = unsafe { scrub_surface(state, &api) } {
                log::error!("vm: lua51 compat surface after openlibs failed: {e}");
            }
        }
        None => log::error!("vm: lua51 compat surface API missing after openlibs"),
    }
}

/// 装上 P1b 桥后，`lua_close` 统一走这里：先清 P1a 源码/私有 PUC state，
/// 再调对应的真正 `lua_close`。
///
/// # Safety
/// `state` 必须是本进程里一个仍存活的 `lua_State*`。
#[allow(non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CloseStateForCurrentVm(state: LuaState) {
    if state.is_null() {
        return;
    }
    let (entry, jit_close, native_close) = {
        let mut rt = lock_runtime();
        (
            rt.states.remove(&(state as usize)),
            rt.jit.as_ref().map(|api| api.lua_close),
            rt.native_lua_close,
        )
    };
    match entry {
        Some(Some(vm)) => {
            vm.clear_puc_dump();
            if let Some(close) = jit_close {
                unsafe { close(state) };
            }
        }
        Some(None) => {
            if let Some(close) = jit_close {
                unsafe { close(state) };
            }
        }
        None => {
            if let Some(close) = native_close {
                unsafe { close(state) };
            } else if let Some(close) = jit_close {
                unsafe { close(state) };
            }
        }
    }
}

/// 当前生效 VM（测试/日志用）。
pub fn current_kind() -> Option<VmKind> {
    let rt = lock_runtime();
    Some(rt.kind)
}

/// 同一 VM 指纹：JIT 用 `luaL_newstate` 地址，game 用 native trampoline 地址。
pub fn vm_fingerprint() -> Option<usize> {
    let rt = lock_runtime();
    match rt.kind {
        VmKind::Jit => rt.jit.as_ref().map(JitApi::fingerprint),
        VmKind::Game => rt
            .game
            .or_else(anchor::native_new_state)
            .map(|f| f as usize),
    }
}

/// 当前 JIT API 表里的名字 → 地址（game 模式返回 None）。
pub fn resolve_api(name: &str) -> Option<usize> {
    let rt = lock_runtime();
    rt.jit.as_ref().and_then(|api| api.resolve(name))
}

/// 回退原因（若有）。
pub fn fallback_reason() -> Option<String> {
    lock_runtime().fallback.clone()
}

/// `lua_gettop`（仅 JIT state）。
///
/// # Safety
/// `state` 必须是本 VM 创建且仍存活的 `lua_State*`。
pub unsafe fn gettop(state: LuaState) -> Option<c_int> {
    let rt = lock_runtime();
    let api = rt.jit.as_ref()?;
    Some(unsafe { (api.lua_gettop)(state) })
}

/// 读 `_VERSION`（仅 JIT state）。
///
/// # Safety
/// `state` 必须是本 VM 创建且仍存活的 `lua_State*`。
pub unsafe fn read_version(state: LuaState) -> Option<String> {
    let rt = lock_runtime();
    let api = rt.jit.as_ref()?;
    let top = unsafe { (api.lua_gettop)(state) };
    unsafe { (api.lua_getfield)(state, LUA_GLOBALSINDEX, c"_VERSION".as_ptr()) };
    let mut len = 0usize;
    let ptr = unsafe { (api.lua_tolstring)(state, -1, &mut len) };
    let version = if ptr.is_null() {
        None
    } else {
        Some(
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned(),
        )
    };
    unsafe { (api.lua_settop)(state, top) };
    version
}

/// `lua_close`（仅 JIT state）。
///
/// # Safety
/// `state` 必须是本 VM 创建且不再使用的 `lua_State*`。
pub unsafe fn close_state(state: LuaState) {
    unsafe { CloseStateForCurrentVm(state) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Mutex, Once, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};

    const SENTINEL: *mut c_void = 0x5EED_0001 as *mut c_void;

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static LOGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

    struct Capture;
    static LOGGER: Capture = Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            LOGS.get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap()
                .push(format!("{} {}", record.level(), record.args()));
        }

        fn flush(&self) {}
    }

    fn test_lock() -> MutexGuard<'static, ()> {
        TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn init_log_capture() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let _ = log::set_logger(&LOGGER);
            log::set_max_level(log::LevelFilter::Trace);
        });
        let _ = LOGS.get_or_init(|| Mutex::new(Vec::new()));
    }

    fn clear_logs() {
        LOGS.get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap()
            .clear();
    }

    fn logs() -> Vec<String> {
        LOGS.get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap()
            .clone()
    }

    fn artifacts() -> Option<(PathBuf, PathBuf)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let puc = root.join("artifacts/liblua51ref-gcc9.so");
        if !puc.exists() {
            return None;
        }
        let candidates = [
            (
                root.join("artifacts/libluajit-p1a.so"),
                root.join("artifacts/signatures_server.json"),
            ),
            (
                PathBuf::from(
                    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/libluajit-p1a.so",
                ),
                PathBuf::from(
                    "/home/jerry/orca/workspaces/DST-luaJIT-rs/exports/signatures_server.json",
                ),
            ),
        ];
        candidates
            .into_iter()
            .find(|(lib, db)| lib.exists() && db.exists())
    }

    fn frozen_api_names(path: &Path) -> Option<(Vec<String>, usize, usize)> {
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
        let symbols = value.get("symbols")?.as_object()?;
        let mut names = Vec::new();
        let mut resolved = 0;
        for (name, sym) in symbols {
            let has_rva = sym
                .get("rva")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|rva| !rva.trim().is_empty());
            if has_rva && crate::lua_api::is_lua_api_name(name) {
                names.push(name.clone());
            }
            if sym.get("how").and_then(serde_json::Value::as_str) != Some("L3") {
                resolved += 1;
            }
        }
        Some((names, symbols.len(), resolved))
    }

    unsafe extern "C" fn fake_native(_alloc: Option<LuaAlloc>, _ud: *mut c_void) -> LuaState {
        SENTINEL
    }

    unsafe extern "C" fn null_native(_alloc: Option<LuaAlloc>, _ud: *mut c_void) -> LuaState {
        std::ptr::null_mut()
    }

    fn set_fake_native() -> usize {
        anchor::set_native_new_state(fake_native);
        fake_native as *const () as usize
    }

    #[test]
    fn abi_sentinel_writes_only_the_plus_0x18_slot() {
        let mut words = [0xAAusize; 4];
        unsafe {
            write_abi_sentinel(words.as_mut_ptr().add(LUAJIT_GCLIST_OFFSET / 8));
        }
        assert_eq!(words, [0xAA, 0xAA, 0xAA, 1]);
    }

    #[test]
    fn p5_execution_error_slots_are_published() {
        let _guard = test_lock();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/libluajit-p1a-p4-p5.so");
        if !path.exists() {
            eprintln!("skip: artifacts/libluajit-p1a-p4-p5.so missing");
            return;
        }
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: path.clone(),
            api_names: Vec::new(),
        });
        assert_eq!(outcome.kind, VmKind::Jit, "{outcome:?}");
        let status = publish_execution_error_storage(0x1111, 0x2222).expect("publish");
        assert_eq!(
            status,
            ExecErrorSlotStatus::Published {
                flag: 0x1111,
                buffer: 0x2222
            }
        );
        let (flag_addr, flag, buffer_addr, buffer) =
            read_execution_error_storage_for_test().expect("slots readable");
        assert_ne!(flag_addr, 0);
        assert_ne!(buffer_addr, 0);
        assert_eq!(buffer, 0x2222);
        assert_eq!(flag, 0x1111);
    }

    #[test]
    fn frozen_db_counts_and_jit_state() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let Some((lib, db)) = artifacts() else {
            eprintln!("skip: artifacts/libluajit-p3.so or signatures_server.json missing");
            return;
        };
        let (names, symbols, resolved) = frozen_api_names(&db).expect("frozen db");
        assert_eq!(symbols, 107, "frozen DB symbol count");
        assert_eq!(resolved, 102, "L1/L2 resolved count");

        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: lib.clone(),
            api_names: names,
        });
        assert_eq!(outcome.kind, VmKind::Jit, "{outcome:?}");
        assert!(outcome.fallback.is_none());
        assert!(outcome.fingerprint.is_some());
        assert!(outcome.jit_symbols >= REQUIRED_SYMBOLS.len());

        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert!(!state.is_null());
        assert_eq!(unsafe { gettop(state) }, Some(0));
        let version = unsafe { read_version(state) }.expect("_VERSION");
        assert!(version.starts_with("Lua 5.1"), "_VERSION={version}");
        assert!(resolve_api("luaL_newstate").is_some());
        assert!(resolve_api("lua_newstate").is_some());
        assert!(resolve_api("lua_close").is_some());
        assert!(resolve_api("lua_pcall").is_some());
        let captured = logs();
        eprintln!("JIT logs: {captured:?}");
        assert!(captured.iter().any(|line| line.contains("mode=jit")));
        unsafe { close_state(state) };
    }

    #[test]
    fn compat_surface_hides_luajit_extensions() {
        let _guard = test_lock();
        init_log_capture();
        let Some((lib, _db)) = artifacts() else {
            eprintln!("skip: artifacts/libluajit-p1a.so missing");
            return;
        };
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: lib,
            api_names: Vec::new(),
        });
        assert_eq!(outcome.kind, VmKind::Jit, "{outcome:?}");
        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert!(!state.is_null());

        let probe = r#"
local G = _G
local res = {}
local okjit = pcall(require, "jit")
res[#res+1] = tostring(rawget(G, "jit"))
res[#res+1] = tostring(okjit)
res[#res+1] = tostring(pcall(require, "jit.opt"))
res[#res+1] = tostring(pcall(require, "ffi"))
res[#res+1] = tostring(rawget(G.debug, "upvalueid"))
res[#res+1] = tostring(rawget(G.debug, "upvaluejoin"))
res[#res+1] = tostring(rawget(G.table, "new"))
res[#res+1] = tostring(rawget(G.string, "buffer"))
res[#res+1] = tostring(rawget(G, "bit") ~= nil)
return table.concat(res, "|")
"#;
        let read = |state: LuaState| unsafe { eval_state_string(state, probe) }.expect("probe");
        let first = read(state);
        assert_eq!(
            first, "nil|false|false|false|nil|nil|nil|nil|true",
            "initial jit surface must be scrubbed: {first}"
        );

        // Simulate the engine calling luaL_openlibs after state creation.
        unsafe { OpenLibsForCurrentVm(state) };
        let second = read(state);
        assert_eq!(
            second, first,
            "luaL_openlibs hook must not restore LuaJIT-only surface"
        );

        unsafe { close_state(state) };
    }

    /// Test helper: compile/run a chunk on `state` and return the top string.
    unsafe fn eval_state_string(state: LuaState, code: &str) -> Result<String, String> {
        let loadbuffer: LuaLLoadBuffer = unsafe {
            std::mem::transmute(
                resolve_api("luaL_loadbuffer").ok_or_else(|| "luaL_loadbuffer missing".to_string())?,
            )
        };
        let pcall: LuaPcallFn = unsafe {
            std::mem::transmute(resolve_api("lua_pcall").ok_or_else(|| "lua_pcall missing".to_string())?)
        };
        let gettop: unsafe extern "C" fn(LuaState) -> c_int = unsafe {
            std::mem::transmute(resolve_api("lua_gettop").ok_or_else(|| "lua_gettop missing".to_string())?)
        };
        let settop: unsafe extern "C" fn(LuaState, c_int) = unsafe {
            std::mem::transmute(resolve_api("lua_settop").ok_or_else(|| "lua_settop missing".to_string())?)
        };
        let tolstring: unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char = unsafe {
            std::mem::transmute(
                resolve_api("lua_tolstring").ok_or_else(|| "lua_tolstring missing".to_string())?,
            )
        };
        let top = unsafe { gettop(state) };
        let status = unsafe {
            loadbuffer(
                state,
                code.as_ptr().cast::<c_char>(),
                code.len(),
                c"=compat-test".as_ptr(),
            )
        };
        if status != 0 {
            let mut len = 0usize;
            let ptr = unsafe { tolstring(state, -1, &mut len) };
            let msg = if ptr.is_null() {
                "<error>".into()
            } else {
                String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) })
                    .into_owned()
            };
            unsafe { settop(state, top) };
            return Err(msg);
        }
        let status = unsafe { pcall(state, 0, 1, 0) };
        if status != 0 {
            let mut len = 0usize;
            let ptr = unsafe { tolstring(state, -1, &mut len) };
            let msg = if ptr.is_null() {
                "<error>".into()
            } else {
                String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) })
                    .into_owned()
            };
            unsafe { settop(state, top) };
            return Err(msg);
        }
        let mut len = 0usize;
        let ptr = unsafe { tolstring(state, -1, &mut len) };
        let out = if ptr.is_null() {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) })
                .into_owned()
        };
        unsafe { settop(state, top) };
        Ok(out)
    }

    #[test]
    fn game_mode_uses_trampoline() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let fp = set_fake_native();
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Game,
            disable_jit_when_server: false,
            libluajit_path: PathBuf::from("unused"),
            api_names: Vec::new(),
        });
        assert_eq!(outcome.kind, VmKind::Game);
        assert_eq!(outcome.fingerprint, Some(fp));
        let state = unsafe { CreateStateForCurrentVm(None, std::ptr::null_mut()) };
        assert_eq!(state, SENTINEL);
        assert_eq!(current_kind(), Some(VmKind::Game));
        eprintln!("GAME logs: {:?}", logs());
    }

    #[test]
    fn disable_jit_when_server_forces_game() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let fp = set_fake_native();
        let outcome = init(VmConfig::from_common(
            dstjit_common::GameLuaType::Jit,
            true,
            PathBuf::from("unused"),
            Vec::new(),
        ));
        assert_eq!(outcome.kind, VmKind::Game);
        assert_eq!(outcome.fingerprint, Some(fp));
        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert_eq!(state, SENTINEL);
        let captured = logs();
        eprintln!("DISABLE logs: {captured:?}");
        assert!(
            captured
                .iter()
                .any(|line| line.contains("disable_jit_when_server=true"))
        );
    }

    #[test]
    fn missing_lib_falls_back_to_game() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let fp = set_fake_native();
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: PathBuf::from("/nonexistent/libluajit-p3.so"),
            api_names: Vec::new(),
        });
        assert_eq!(outcome.kind, VmKind::Game);
        assert_eq!(outcome.fingerprint, Some(fp));
        assert!(
            outcome
                .fallback
                .as_deref()
                .is_some_and(|e| e.contains("dlopen")),
            "{outcome:?}"
        );
        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert_eq!(state, SENTINEL);
        let captured = logs();
        eprintln!("FALLBACK-LIB logs: {captured:?}");
        assert!(
            captured
                .iter()
                .any(|line| line.contains("ERROR") && line.contains("falling back to game"))
        );
    }

    #[test]
    fn missing_symbol_falls_back_and_names_it() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let Some((lib, _db)) = artifacts() else {
            eprintln!("skip: artifacts/libluajit-p3.so missing");
            return;
        };
        let copy = temp_copy(&lib);
        let bytes = fs::read(&copy).expect("read copy");
        let mut patched = bytes.clone();
        let needle = b"luaL_newstate\0";
        let mut found = 0;
        for window in patched.windows(needle.len()) {
            if window == needle {
                found += 1;
            }
        }
        let mut pos = 0;
        while let Some(rel) = patched[pos..]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let at = pos + rel + needle.len() - 2;
            patched[at] = b'X';
            pos += rel + needle.len();
        }
        assert!(found > 0, "luaL_newstate string not found");
        fs::write(&copy, patched).expect("write patched copy");
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o755)).expect("chmod");

        let fp = set_fake_native();
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: copy.clone(),
            api_names: Vec::new(),
        });
        assert_eq!(outcome.kind, VmKind::Game);
        assert_eq!(outcome.fingerprint, Some(fp));
        assert!(
            outcome
                .fallback
                .as_deref()
                .is_some_and(|e| e.contains("luaL_newstate")),
            "{outcome:?}"
        );
        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert_eq!(state, SENTINEL);
        let captured = logs();
        eprintln!("FALLBACK-SYMBOL logs: {captured:?}");
        assert!(captured.iter().any(|line| line.contains("luaL_newstate")));
        let _ = fs::remove_file(&copy);
    }

    #[test]
    fn game_failure_returns_null() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        anchor::set_native_new_state(null_native);
        let _ = init(VmConfig {
            lua_vm_type: VmKind::Game,
            disable_jit_when_server: false,
            libluajit_path: PathBuf::from("unused"),
            api_names: Vec::new(),
        });
        let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
        assert!(state.is_null());
        let captured = logs();
        eprintln!("GAME-NULL logs: {captured:?}");
        assert!(
            captured
                .iter()
                .any(|line| line.contains("game state creation failed"))
        );
    }

    #[test]
    fn n_states_share_one_vm_fingerprint() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let Some((lib, db)) = artifacts() else {
            eprintln!("skip: artifacts missing");
            return;
        };
        let (names, _, _) = frozen_api_names(&db).expect("frozen db");
        let outcome = init(VmConfig {
            lua_vm_type: VmKind::Jit,
            disable_jit_when_server: false,
            libluajit_path: lib,
            api_names: names,
        });
        assert_eq!(outcome.kind, VmKind::Jit);
        let fingerprint = vm_fingerprint().expect("jit fingerprint");
        eprintln!("VM fingerprint (luaL_newstate) = 0x{fingerprint:x}");

        let mut states = Vec::new();
        for _ in 0..8 {
            let state = unsafe { create_state_for_current_vm(None, std::ptr::null_mut()) };
            assert!(!state.is_null());
            assert_eq!(unsafe { gettop(state) }, Some(0));
            assert!(unsafe { read_version(state) }.is_some_and(|v| v.starts_with("Lua 5.1")));
            assert_eq!(current_kind(), Some(VmKind::Jit));
            assert_eq!(vm_fingerprint(), Some(fingerprint));
            states.push(state);
        }
        for state in states {
            unsafe { close_state(state) };
        }
    }

    fn temp_copy(lib: &Path) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("dstjit-vm-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let copy = dir.join("libluajit-p3-missing-symbol.so");
        fs::copy(lib, &copy).expect("copy lib");
        copy
    }
}
