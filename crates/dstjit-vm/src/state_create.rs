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
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::anchor::{self, LuaNewStateFn};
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
    "luaL_openlibs",
    "lua_close",
    "lua_gettop",
    "lua_settop",
    "lua_getfield",
    "lua_tolstring",
    "lua_pcall",
];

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
        let cpath = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "library path contains NUL".to_string())?;
        let handle = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err(format!("dlopen {}: {}", path.display(), dlerror_string()));
        }

        let mut symbols = HashMap::new();
        for name in REQUIRED_SYMBOLS {
            let cname = CString::new(*name).map_err(|_| "symbol contains NUL".to_string())?;
            let ptr = unsafe { libc::dlsym(handle, cname.as_ptr()) };
            if ptr.is_null() {
                return Err(format!("missing symbol {name}"));
            }
            symbols.insert((*name).to_string(), ptr as usize);
        }

        // 签名库里 resolved 的名字：库里没有的（内部函数）跳过，不阻止 JIT。
        for name in api_names {
            if !crate::lua_api::is_lua_api_name(name) || symbols.contains_key(name) {
                continue;
            }
            let Ok(cname) = CString::new(name.as_str()) else {
                continue;
            };
            let ptr = unsafe { libc::dlsym(handle, cname.as_ptr()) };
            if !ptr.is_null() {
                symbols.insert(name.clone(), ptr as usize);
            }
        }

        let addr = |name: &str| -> usize {
            *symbols
                .get(name)
                .expect("required symbol must have been resolved")
        };
        // 库句柄故意不 dlclose：state 存活期间代码必须一直映射。
        Ok(Self {
            luaL_newstate: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn() -> LuaState>(addr(
                    "luaL_newstate",
                ))
            },
            luaL_openlibs: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState)>(addr("luaL_openlibs"))
            },
            lua_close: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState)>(addr("lua_close"))
            },
            lua_gettop: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState) -> c_int>(addr(
                    "lua_gettop",
                ))
            },
            lua_settop: unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn(LuaState, c_int)>(addr(
                    "lua_settop",
                ))
            },
            lua_getfield: unsafe {
                std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int,
                >(addr("lua_getfield"))
            },
            lua_tolstring: unsafe {
                std::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
                >(addr("lua_tolstring"))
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
        Ok(state)
    }

    fn fingerprint(&self) -> usize {
        self.luaL_newstate as usize
    }

    fn symbol_count(&self) -> usize {
        self.symbols.len()
    }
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
}

static RUNTIME: OnceLock<Mutex<VmRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<VmRuntime> {
    RUNTIME.get_or_init(|| {
        Mutex::new(VmRuntime {
            kind: VmKind::Game,
            jit: None,
            game: None,
            fallback: None,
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
    let mut rt = lock_runtime();

    if rt.kind == VmKind::Jit {
        let result = rt.jit.as_ref().map(JitApi::create_state);
        match result {
            Some(Ok(state)) => return state,
            Some(Err(e)) => {
                log::error!("vm: jit create_state failed: {e}; falling back to game");
                rt.fallback = Some(e);
                rt.kind = VmKind::Game;
            }
            None => {
                log::error!("vm: jit selected but api table missing; falling back to game");
                rt.kind = VmKind::Game;
            }
        }
    }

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

/// C ABI 入口，名字与上游一致。
#[allow(non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn CreateStateForCurrentVm(
    alloc: Option<LuaAlloc>,
    ud: *mut c_void,
) -> LuaState {
    unsafe { create_state_for_current_vm(alloc, ud) }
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
    let rt = lock_runtime();
    if let Some(api) = rt.jit.as_ref() {
        unsafe { (api.lua_close)(state) };
    }
}

fn dlerror_string() -> String {
    let ptr = unsafe { libc::dlerror() };
    if ptr.is_null() {
        "unknown dlerror".into()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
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
        let candidates = [
            (
                root.join("artifacts/libluajit-p3.so"),
                root.join("artifacts/signatures_server.json"),
            ),
            (
                PathBuf::from(
                    "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/libluajit-p3.so",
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
    fn frozen_db_counts_and_jit_state() {
        let _guard = test_lock();
        init_log_capture();
        clear_logs();
        let Some((lib, db)) = artifacts() else {
            eprintln!("skip: artifacts/libluajit-p3.so or signatures_server.json missing");
            return;
        };
        let (names, symbols, resolved) = frozen_api_names(&db).expect("frozen db");
        assert_eq!(symbols, 96, "frozen DB symbol count");
        assert_eq!(resolved, 91, "L1/L2 resolved count");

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
