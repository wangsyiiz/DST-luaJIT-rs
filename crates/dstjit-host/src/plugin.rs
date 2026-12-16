//! 插件接口骨架 —— 只留接口，不实现插件系统（`docs/06-plugin-interface.md`）。
//!
//! 现在：静态注册表（编译期数组）+ 阶段排序 + 命名服务；零插件也要能跑通。

use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

pub const PLUGIN_ABI_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// 宿主核心（注入、配置、日志、崩溃护栏）
    Core = 0,
    /// VM 替换（core.vm 的等价物，我们自己）
    CoreVm = 1,
    /// 以后的原生插件
    EarlyNative = 2,
    /// 以后的 Lua 面插件
    AfterModMain = 3,
}

pub type InitFn = unsafe extern "C" fn(host: *mut HostAbi) -> bool;

#[repr(C)]
pub struct PluginDesc {
    pub abi: u32,
    pub id: *const c_char,
    pub phase: Phase,
    pub priority: i32,
    pub init: Option<InitFn>,
    pub unload: Option<unsafe extern "C" fn()>,
}

/// 宿主能力表（C ABI；只增不改，v2 再加字段）。
#[repr(C)]
pub struct HostAbi {
    pub abi: u32,
    pub is_client: bool,
    pub register_service: unsafe extern "C" fn(*const c_char, *mut c_void) -> bool,
    pub get_service: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    pub log: unsafe extern "C" fn(u32, *const c_char),
}

static SERVICES: Mutex<Option<BTreeMap<String, usize>>> = Mutex::new(None);

pub fn registry() -> std::sync::MutexGuard<'static, Option<BTreeMap<String, usize>>> {
    match SERVICES.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// 现在必须发布的四个服务名（即使没有插件消费者）。
pub const SERVICE_PUC51_DUMP: &str = "ds_lua_puc51_dump";
pub const SERVICE_GAME_LUA_CONTEXT: &str = "ds_core_vm_get_game_lua_context";
pub const SERVICE_LUA_EVENT_LISTENER: &str = "ds_register_lua_event_listener";
pub const SERVICE_ALLOC_RELAY: &str = "ds_alloc_relay";

// PluginDesc 只含指针与函数指针，注册后不再修改；跨线程共享是安全的。
unsafe impl Sync for PluginDesc {}
unsafe impl Send for PluginDesc {}

/// 静态注册表：现在是空的（core.vm 直接编在宿主里）。
pub static PLUGINS: &[&PluginDesc] = &[];
