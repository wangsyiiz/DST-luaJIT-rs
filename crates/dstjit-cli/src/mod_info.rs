//! `dstjit mod info`：在沙箱里执行 `modinfo.lua` 取元数据。
//!
//! 用仓库的 PUC Lua 5.1 参考实现（`liblua51ref-gcc9.so`）建独立 state，只开纯
//! Lua 基础库，禁 `io`/`os`/`require`/`dofile`/`loadfile`/`print`，并设置指令数
//! 上限与 1 秒墙钟超时。执行后读取全局 `name`、`configuration_options`、
//! `api_version`、`dst_compatible` 转成 JSON。

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Number, Value, json};

use crate::release;
use crate::util::{ServerPaths, default_dir};

type LuaState = *mut c_void;
type LuaDebug = *mut c_void;

const LUA_GLOBALSINDEX: c_int = -10002;
const LUA_TNIL: c_int = 0;
const LUA_TBOOLEAN: c_int = 1;
const LUA_TNUMBER: c_int = 3;
const LUA_TSTRING: c_int = 4;
const LUA_TTABLE: c_int = 5;
const LUA_MASKCOUNT: c_int = 1 << 3;

const HOOK_COUNT: c_int = 10_000;
const INSTRUCTION_LIMIT: usize = 2_000_000;
const WALL_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_TABLE_DEPTH: usize = 24;

const INSTRUCTION_ERROR: &CStr = c"modinfo 执行超过 200 万条指令";
const TIMEOUT_ERROR: &CStr = c"modinfo 执行超过 1 秒";

#[derive(Clone, Copy)]
struct HookBudget {
    instructions: usize,
    started: Instant,
}

thread_local! {
    static HOOK_BUDGET: Cell<Option<HookBudget>> = const { Cell::new(None) };
}

unsafe extern "C" fn instruction_hook(state: LuaState, _debug: LuaDebug) {
    let Some(mut budget) = HOOK_BUDGET.with(Cell::get) else {
        return;
    };
    budget.instructions = budget.instructions.saturating_add(HOOK_COUNT as usize);
    let over_instructions = budget.instructions > INSTRUCTION_LIMIT;
    let over_time = budget.started.elapsed() > WALL_TIMEOUT;
    HOOK_BUDGET.with(|cell| cell.set(Some(budget)));
    if over_instructions || over_time {
        let message = if over_instructions {
            INSTRUCTION_ERROR
        } else {
            TIMEOUT_ERROR
        };
        if let Some(api) = API.with(Cell::get) {
            unsafe {
                // 错误串是静态 CStr，lua 会复制进 state。
                (api.lua_pushstring)(state, message.as_ptr());
                (api.lua_error)(state);
            }
        }
    }
}

// 钩子只拿到 state，不能把 &PucApi 传进去；函数指针在装钩的线程里是唯一的，
// 所以用线程局部副本取 LOAD 函数指针。
thread_local! {
    static API: Cell<Option<ApiFns>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct ApiFns {
    lua_pushstring: unsafe extern "C" fn(LuaState, *const c_char) -> *const c_char,
    lua_error: unsafe extern "C" fn(LuaState) -> c_int,
}

#[allow(non_snake_case)]
struct PucApi {
    handle: *mut c_void,
    luaL_newstate: unsafe extern "C" fn() -> LuaState,
    luaL_openlibs: unsafe extern "C" fn(LuaState),
    lua_close: unsafe extern "C" fn(LuaState),
    luaL_loadstring: unsafe extern "C" fn(LuaState, *const c_char) -> c_int,
    lua_pcall: unsafe extern "C" fn(LuaState, c_int, c_int, c_int) -> c_int,
    lua_gettop: unsafe extern "C" fn(LuaState) -> c_int,
    lua_settop: unsafe extern "C" fn(LuaState, c_int),
    lua_getfield: unsafe extern "C" fn(LuaState, c_int, *const c_char) -> c_int,
    lua_setfield: unsafe extern "C" fn(LuaState, c_int, *const c_char),
    lua_pushnil: unsafe extern "C" fn(LuaState),
    lua_pushstring: unsafe extern "C" fn(LuaState, *const c_char) -> *const c_char,
    lua_next: unsafe extern "C" fn(LuaState, c_int) -> c_int,
    lua_type: unsafe extern "C" fn(LuaState, c_int) -> c_int,
    lua_tolstring: unsafe extern "C" fn(LuaState, c_int, *mut usize) -> *const c_char,
    lua_tonumber: unsafe extern "C" fn(LuaState, c_int) -> f64,
    lua_toboolean: unsafe extern "C" fn(LuaState, c_int) -> c_int,
    lua_topointer: unsafe extern "C" fn(LuaState, c_int) -> *const c_void,
    lua_sethook: unsafe extern "C" fn(
        LuaState,
        Option<unsafe extern "C" fn(LuaState, LuaDebug)>,
        c_int,
        c_int,
    ),
    lua_error: unsafe extern "C" fn(LuaState) -> c_int,
}

impl Drop for PucApi {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }
}

unsafe fn symbol<T: Copy>(handle: *mut c_void, name: &str) -> Result<T, String> {
    let cname = CString::new(name).map_err(|_| format!("符号名含 NUL: {name}"))?;
    let pointer = unsafe { libc::dlsym(handle, cname.as_ptr()) };
    if pointer.is_null() {
        return Err(format!("参考库缺少符号 {name}"));
    }
    Ok(unsafe { std::mem::transmute_copy(&pointer) })
}

impl PucApi {
    fn load(path: &Path) -> Result<Self, String> {
        let cpath = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| format!("库路径含 NUL: {}", path.display()))?;
        let handle = unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            let error = unsafe {
                let pointer = libc::dlerror();
                if pointer.is_null() {
                    "未知 dlopen 错误".to_string()
                } else {
                    CStr::from_ptr(pointer).to_string_lossy().into_owned()
                }
            };
            return Err(format!("dlopen {} 失败: {error}", path.display()));
        }
        let loaded = (|| unsafe {
            Ok(Self {
                handle,
                luaL_newstate: symbol(handle, "luaL_newstate")?,
                luaL_openlibs: symbol(handle, "luaL_openlibs")?,
                lua_close: symbol(handle, "lua_close")?,
                luaL_loadstring: symbol(handle, "luaL_loadstring")?,
                lua_pcall: symbol(handle, "lua_pcall")?,
                lua_gettop: symbol(handle, "lua_gettop")?,
                lua_settop: symbol(handle, "lua_settop")?,
                lua_getfield: symbol(handle, "lua_getfield")?,
                lua_setfield: symbol(handle, "lua_setfield")?,
                lua_pushnil: symbol(handle, "lua_pushnil")?,
                lua_pushstring: symbol(handle, "lua_pushstring")?,
                lua_next: symbol(handle, "lua_next")?,
                lua_type: symbol(handle, "lua_type")?,
                lua_tolstring: symbol(handle, "lua_tolstring")?,
                lua_tonumber: symbol(handle, "lua_tonumber")?,
                lua_toboolean: symbol(handle, "lua_toboolean")?,
                lua_topointer: symbol(handle, "lua_topointer")?,
                lua_sethook: symbol(handle, "lua_sethook")?,
                lua_error: symbol(handle, "lua_error")?,
            })
        })();
        if loaded.is_err() {
            unsafe {
                libc::dlclose(handle);
            }
        }
        loaded
    }
}

/// 已加载的 PUC Lua 参考实现。可在同一个进程里复用来执行多个 modinfo。
pub struct PucLua {
    api: PucApi,
}

impl PucLua {
    #[allow(dead_code)]
    pub fn load(explicit: Option<&Path>) -> Result<Self, String> {
        Self::load_with_dir(explicit, None)
    }

    pub fn load_with_dir(
        explicit: Option<&Path>,
        server_dir: Option<&Path>,
    ) -> Result<Self, String> {
        let path = resolve_ref_so_in(explicit, server_dir).ok_or_else(|| {
            "找不到 liblua51ref-gcc9.so（可用 --ref-so 或 DSTJIT_REF_SO 指定）".to_string()
        })?;
        Ok(Self {
            api: PucApi::load(&path)?,
        })
    }

    /// 执行模组目录里的 modinfo.lua，失败时返回 `ok:false` 记录。
    pub fn read(&self, mod_dir: &Path, id: &str, locale: &str) -> ModInfo {
        match self.read_inner(mod_dir, locale) {
            Ok(metadata) => ModInfo {
                id: id.to_string(),
                ok: true,
                error: None,
                name: metadata.name,
                description: metadata.description,
                author: metadata.author,
                version: metadata.version,
                configuration_options: metadata.configuration_options,
                api_version: metadata.api_version,
                dst_compatible: metadata.dst_compatible,
                client_only_mod: metadata.client_only_mod,
                all_clients_require_mod: metadata.all_clients_require_mod,
                locale: locale.to_string(),
            },
            Err(error) => ModInfo::failure(id, error, locale),
        }
    }

    fn read_inner(&self, mod_dir: &Path, locale: &str) -> Result<Metadata, String> {
        let path = mod_dir.join("modinfo.lua");
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("读取 {} 失败: {error}", path.display()))?;
        let code =
            CString::new(text.as_bytes()).map_err(|_| format!("{} 含 NUL 字节", path.display()))?;
        let locale =
            CString::new(locale.as_bytes()).map_err(|_| "locale 含 NUL 字节".to_string())?;

        let state = unsafe { (self.api.luaL_newstate)() };
        if state.is_null() {
            return Err("luaL_newstate 返回 NULL".to_string());
        }
        let guard = StateGuard {
            api: &self.api,
            state,
        };
        unsafe {
            (guard.api.luaL_openlibs)(guard.state);
            for name in [
                "io", "os", "package", "debug", "require", "dofile", "loadfile", "print",
            ] {
                let cname = CString::new(name).map_err(|_| format!("禁用库名含 NUL: {name}"))?;
                (guard.api.lua_pushnil)(guard.state);
                (guard.api.lua_setfield)(guard.state, LUA_GLOBALSINDEX, cname.as_ptr());
            }
            let key = CString::new("locale").map_err(|_| "locale 键名含 NUL".to_string())?;
            (guard.api.lua_pushstring)(guard.state, locale.as_ptr());
            (guard.api.lua_setfield)(guard.state, LUA_GLOBALSINDEX, key.as_ptr());

            if (guard.api.luaL_loadstring)(guard.state, code.as_ptr()) != 0 {
                return Err(take_top_string(&guard.api, guard.state, "modinfo 语法错误"));
            }

            API.with(|cell| {
                cell.set(Some(ApiFns {
                    lua_pushstring: guard.api.lua_pushstring,
                    lua_error: guard.api.lua_error,
                }))
            });
            HOOK_BUDGET.with(|cell| {
                cell.set(Some(HookBudget {
                    instructions: 0,
                    started: Instant::now(),
                }))
            });
            (guard.api.lua_sethook)(
                guard.state,
                Some(instruction_hook),
                LUA_MASKCOUNT,
                HOOK_COUNT,
            );
            let status = (guard.api.lua_pcall)(guard.state, 0, 0, 0);
            (guard.api.lua_sethook)(guard.state, None, 0, 0);
            HOOK_BUDGET.with(|cell| cell.set(None));
            API.with(|cell| cell.set(None));
            if status != 0 {
                return Err(take_top_string(&guard.api, guard.state, "modinfo 执行失败"));
            }

            read_metadata(&guard.api, guard.state)
        }
    }
}

struct StateGuard<'a> {
    api: &'a PucApi,
    state: LuaState,
}

impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.api.lua_close)(self.state);
        }
    }
}

struct Metadata {
    name: Option<String>,
    description: Option<String>,
    author: Option<String>,
    version: Option<String>,
    configuration_options: Value,
    api_version: Option<Value>,
    dst_compatible: Option<Value>,
    client_only_mod: Option<Value>,
    all_clients_require_mod: Option<Value>,
}

unsafe fn read_metadata(api: &PucApi, state: LuaState) -> Result<Metadata, String> {
    unsafe {
        let name = read_string_opt(api, state, "name")?;
        let description = read_string_opt(api, state, "description")?;
        let author = read_string_opt(api, state, "author")?;
        let version = read_string_opt(api, state, "version")?;
        let configuration_options = read_options(api, state)?;
        let api_version = read_number_or_string(api, state, "api_version")?;
        let dst_compatible = read_bool(api, state, "dst_compatible")?;
        let client_only_mod = read_bool(api, state, "client_only_mod")?;
        let all_clients_require_mod = read_bool(api, state, "all_clients_require_mod")?;
        Ok(Metadata {
            name,
            description,
            author,
            version,
            configuration_options,
            api_version,
            dst_compatible,
            client_only_mod,
            all_clients_require_mod,
        })
    }
}

unsafe fn read_string_opt(
    api: &PucApi,
    state: LuaState,
    name: &str,
) -> Result<Option<String>, String> {
    let field = CString::new(name).map_err(|_| format!("字段名含 NUL: {name}"))?;
    unsafe {
        (api.lua_settop)(state, 0);
        (api.lua_getfield)(state, LUA_GLOBALSINDEX, field.as_ptr());
        let ty = (api.lua_type)(state, -1);
        let value = match ty {
            LUA_TNIL => None,
            LUA_TSTRING => Some(top_string(api, state)?),
            _ => {
                (api.lua_settop)(state, 0);
                return Err(format!("{name} 类型不是字符串（lua_type={ty}）"));
            }
        };
        (api.lua_settop)(state, 0);
        Ok(value)
    }
}

unsafe fn read_options(api: &PucApi, state: LuaState) -> Result<Value, String> {
    let field = CString::new("configuration_options").map_err(|_| "字段名含 NUL".to_string())?;
    unsafe {
        (api.lua_settop)(state, 0);
        (api.lua_getfield)(state, LUA_GLOBALSINDEX, field.as_ptr());
        let ty = (api.lua_type)(state, -1);
        let value = match ty {
            LUA_TNIL => Value::Array(Vec::new()),
            LUA_TTABLE => {
                let mut seen = HashSet::new();
                let value = value_to_json(api, state, -1, 0, &mut seen)?;
                if matches!(&value, Value::Object(map) if map.is_empty()) {
                    Value::Array(Vec::new())
                } else {
                    value
                }
            }
            _ => {
                (api.lua_settop)(state, 0);
                return Err(format!("configuration_options 类型不是表（lua_type={ty}）"));
            }
        };
        (api.lua_settop)(state, 0);
        Ok(value)
    }
}

unsafe fn read_number_or_string(
    api: &PucApi,
    state: LuaState,
    name: &str,
) -> Result<Option<Value>, String> {
    let field = CString::new(name).map_err(|_| format!("字段名含 NUL: {name}"))?;
    unsafe {
        (api.lua_settop)(state, 0);
        (api.lua_getfield)(state, LUA_GLOBALSINDEX, field.as_ptr());
        let ty = (api.lua_type)(state, -1);
        let value = match ty {
            LUA_TNIL => None,
            LUA_TNUMBER => Some(number_json((api.lua_tonumber)(state, -1))),
            LUA_TSTRING => Some(Value::String(top_string(api, state)?)),
            _ => {
                (api.lua_settop)(state, 0);
                return Err(format!("{name} 类型不正确（lua_type={ty}）"));
            }
        };
        (api.lua_settop)(state, 0);
        Ok(value)
    }
}

unsafe fn read_bool(api: &PucApi, state: LuaState, name: &str) -> Result<Option<Value>, String> {
    let field = CString::new(name).map_err(|_| format!("字段名含 NUL: {name}"))?;
    unsafe {
        (api.lua_settop)(state, 0);
        (api.lua_getfield)(state, LUA_GLOBALSINDEX, field.as_ptr());
        let ty = (api.lua_type)(state, -1);
        let value = match ty {
            LUA_TNIL => None,
            LUA_TBOOLEAN => Some(Value::Bool((api.lua_toboolean)(state, -1) != 0)),
            _ => {
                (api.lua_settop)(state, 0);
                return Err(format!("{name} 类型不是布尔（lua_type={ty}）"));
            }
        };
        (api.lua_settop)(state, 0);
        Ok(value)
    }
}

unsafe fn value_to_json(
    api: &PucApi,
    state: LuaState,
    index: c_int,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> Result<Value, String> {
    let absolute = if index < 0 {
        (unsafe { (api.lua_gettop)(state) }) + index + 1
    } else {
        index
    };
    let ty = unsafe { (api.lua_type)(state, absolute) };
    match ty {
        LUA_TNIL => Ok(Value::Null),
        LUA_TBOOLEAN => Ok(Value::Bool(
            unsafe { (api.lua_toboolean)(state, absolute) } != 0,
        )),
        LUA_TNUMBER => Ok(number_json(unsafe { (api.lua_tonumber)(state, absolute) })),
        LUA_TSTRING => Ok(Value::String(unsafe {
            value_string(api, state, absolute)?
        })),
        LUA_TTABLE => unsafe { table_to_json(api, state, absolute, depth, seen) },
        _ => Err(format!("不支持的值类型（lua_type={ty}）")),
    }
}

unsafe fn value_string(api: &PucApi, state: LuaState, index: c_int) -> Result<String, String> {
    let mut len = 0usize;
    let pointer = unsafe { (api.lua_tolstring)(state, index, &mut len) };
    if pointer.is_null() {
        return Err("读取字符串失败".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, len) };
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

unsafe fn table_to_json(
    api: &PucApi,
    state: LuaState,
    index: c_int,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> Result<Value, String> {
    if depth > MAX_TABLE_DEPTH {
        return Err("表嵌套过深".to_string());
    }
    let pointer = unsafe { (api.lua_topointer)(state, index) } as usize;
    if pointer != 0 && !seen.insert(pointer) {
        return Err("表存在循环引用".to_string());
    }
    let result = (|| {
        let base = unsafe { (api.lua_gettop)(state) };
        let mut entries: Vec<(TableKey, Value)> = Vec::new();
        unsafe {
            (api.lua_pushnil)(state);
            while (api.lua_next)(state, index) != 0 {
                let key = table_key(api, state, -2)?;
                let value = value_to_json(api, state, -1, depth + 1, seen)?;
                entries.push((key, value));
                // 只弹值，保留 key 给下一次 lua_next。
                (api.lua_settop)(state, base + 1);
            }
        }
        Ok(entries_to_json(entries))
    })();
    seen.remove(&pointer);
    result
}

#[derive(Clone)]
enum TableKey {
    Array(usize),
    Other,
    Name(String),
}

unsafe fn table_key(api: &PucApi, state: LuaState, index: c_int) -> Result<TableKey, String> {
    let ty = unsafe { (api.lua_type)(state, index) };
    match ty {
        LUA_TNUMBER => {
            let number = unsafe { (api.lua_tonumber)(state, index) };
            if number.fract() == 0.0 && number > 0.0 && number <= usize::MAX as f64 {
                // 先记下数字 key 本身；字符串 key 另存一份用于对象输出。
                Ok(TableKey::Array(number as usize))
            } else {
                Ok(TableKey::Other)
            }
        }
        LUA_TSTRING => {
            let text = unsafe { value_string(api, state, index)? };
            Ok(TableKey::Name(text))
        }
        LUA_TBOOLEAN => {
            let text = if unsafe { (api.lua_toboolean)(state, index) } != 0 {
                "true".to_string()
            } else {
                "false".to_string()
            };
            Ok(TableKey::Name(text))
        }
        _ => Ok(TableKey::Other),
    }
}

fn entries_to_json(entries: Vec<(TableKey, Value)>) -> Value {
    let count = entries.len();
    let mut array_keys: Vec<usize> = Vec::new();
    let mut keys_are_array = count > 0;
    for (key, _) in &entries {
        match key {
            TableKey::Array(index) if *index >= 1 && *index <= count => array_keys.push(*index),
            _ => {
                keys_are_array = false;
                break;
            }
        }
    }
    if keys_are_array {
        array_keys.sort_unstable();
        array_keys.dedup();
        if array_keys.len() == count && array_keys.first() == Some(&1) {
            let mut values: Vec<Option<Value>> = vec![None; count];
            for (key, value) in entries {
                if let TableKey::Array(index) = key {
                    values[index - 1] = Some(value);
                }
            }
            return Value::Array(values.into_iter().map(Option::unwrap).collect());
        }
    }

    let mut object = Map::new();
    for (key, value) in entries {
        match key {
            TableKey::Array(index) => {
                object.insert(index.to_string(), value);
            }
            TableKey::Name(text) => {
                object.insert(text, value);
            }
            TableKey::Other => {}
        }
    }
    Value::Object(object)
}

fn number_json(value: f64) -> Value {
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        return Value::from(value as i64);
    }
    Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

unsafe fn take_top_string(api: &PucApi, state: LuaState, fallback: &str) -> String {
    let mut len = 0usize;
    let pointer = unsafe { (api.lua_tolstring)(state, -1, &mut len) };
    let text = if pointer.is_null() {
        fallback.to_string()
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    unsafe {
        (api.lua_settop)(state, -2);
    }
    if text.trim().is_empty() {
        fallback.to_string()
    } else {
        text
    }
}

unsafe fn top_string(api: &PucApi, state: LuaState) -> Result<String, String> {
    let mut len = 0usize;
    let pointer = unsafe { (api.lua_tolstring)(state, -1, &mut len) };
    if pointer.is_null() {
        return Err("读取字符串失败".to_string());
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer as *const u8, len) };
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

/// 单个 mod 的 `mod info` 结果。
#[derive(Debug, Clone)]
pub struct ModInfo {
    pub id: String,
    pub ok: bool,
    pub error: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub version: Option<String>,
    pub configuration_options: Value,
    pub api_version: Option<Value>,
    pub dst_compatible: Option<Value>,
    pub client_only_mod: Option<Value>,
    pub all_clients_require_mod: Option<Value>,
    pub locale: String,
}

impl ModInfo {
    pub fn failure(id: impl Into<String>, error: impl Into<String>, locale: &str) -> Self {
        Self {
            id: id.into(),
            ok: false,
            error: Some(error.into()),
            name: None,
            description: None,
            author: None,
            version: None,
            configuration_options: Value::Null,
            api_version: None,
            dst_compatible: None,
            client_only_mod: None,
            all_clients_require_mod: None,
            locale: locale.to_string(),
        }
    }

    pub fn to_json(&self) -> Value {
        if !self.ok {
            return json!({
                "id": self.id,
                "ok": false,
                "error": self.error.clone().unwrap_or_default(),
                "locale": self.locale,
            });
        }
        json!({
            "id": self.id,
            "ok": true,
            "name": self.name.clone().unwrap_or_default(),
            "configuration_options": self.configuration_options,
            "api_version": self.api_version,
            "dst_compatible": self.dst_compatible,
            "locale": self.locale,
        })
    }
}

pub fn run_info(opts: InfoOptions) -> Result<(), crate::util::CliError> {
    let dir = crate::util::default_dir(opts.dir);
    let mods = dir.join("mods");
    let locale = opts.locale.unwrap_or_else(|| "en".to_string());
    if opts.all && opts.modid.is_some() {
        return Err(crate::util::CliError::usage(
            "mod info: <id> 与 --all 只能二选一",
        ));
    }
    let ids = match &opts.modid {
        Some(raw) => vec![crate::mod_cmd::parse_modid(raw)?],
        None if opts.all => crate::mod_cmd::list_modids(&mods)?,
        None => {
            return Err(crate::util::CliError::usage("mod info: 需要 <id> 或 --all"));
        }
    };

    let puc = PucLua::load_with_dir(opts.ref_so.as_deref(), Some(dir.as_path()))
        .map_err(|error| crate::util::CliError::usage(format!("mod info: {error}")))?;
    let infos: Vec<ModInfo> = ids
        .iter()
        .map(|id| puc.read(&mods.join(id), id, &locale))
        .collect();

    if opts.json {
        if opts.all {
            let records: Vec<Value> = infos.iter().map(ModInfo::to_json).collect();
            println!("{}", json!({ "mods": records }));
        } else if let Some(info) = infos.first() {
            println!("{}", info.to_json());
        }
    } else {
        for info in &infos {
            if info.ok {
                let options = info
                    .configuration_options
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or(0);
                println!(
                    "modid={} name={} options={} locale={}",
                    info.id,
                    info.name.as_deref().unwrap_or(""),
                    options,
                    info.locale
                );
            } else {
                println!(
                    "modid={} ok=false locale={} error={}",
                    info.id,
                    info.locale,
                    info.error.as_deref().unwrap_or("")
                );
            }
        }
    }
    Ok(())
}

pub struct InfoOptions {
    pub modid: Option<String>,
    pub dir: Option<PathBuf>,
    pub all: bool,
    pub json: bool,
    pub locale: Option<String>,
    pub ref_so: Option<PathBuf>,
}

#[allow(dead_code)]
pub fn resolve_ref_so(explicit: Option<&Path>) -> Option<PathBuf> {
    resolve_ref_so_in(explicit, None)
}

pub fn resolve_ref_so_in(
    explicit: Option<&Path>,
    server_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = explicit
        && path.is_file()
    {
        return Some(path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("DSTJIT_REF_SO").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    let mut candidates = Vec::new();
    if let Some(dir) = server_dir {
        candidates.push(ServerPaths::new(dir).lib.join(release::LUA51REF_NAME));
    }
    let default_server = default_dir(None);
    candidates.push(ServerPaths::new(&default_server).lib.join(release::LUA51REF_NAME));
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        candidates.push(parent.join(release::LUA51REF_NAME));
    }
    if let Ok(home) = release::dstjit_home() {
        candidates.push(home.join(release::LUA51REF_NAME));
    }
    candidates.push(PathBuf::from("artifacts/liblua51ref-gcc9.so"));
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/liblua51ref-gcc9.so"),
    );
    candidates.push(PathBuf::from(
        "/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so",
    ));
    candidates.into_iter().find(|path| path.is_file())
}
