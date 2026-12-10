# 06 · 插件接口（现在只留骨架，不实现插件系统）

> 决策（2026-12-10，所有者）：**只做 VM 替换 + 兼容层**；插件系统**留接口**，后续再实现。
> 本文定义"接口"到底留到什么程度，保证以后加插件不需要重构宿主。

## 留什么 / 不留什么

| 留（现在就写，代码量很小） | 不留（后续再实现） |
|---|---|
| `PluginDesc`（id / 阶段 / 优先级 / 依赖 / init / unload） | 动态加载 `plugin_*.so`（`dlopen`） |
| `Host` C ABI 表（服务注册/取用、配置读取、日志、中继页分配） | 插件包管理、modinfo 解析、游戏内管理 UI |
| 阶段枚举与加载顺序 | OptionSchema 全量（现在只登记我们自己要用的键） |
| **命名服务**（`ds_lua_puc51_dump` 等） | 依赖/冲突求解、软依赖、`can_load` 平台门 |
| 静态注册表（编译期数组） | 外部插件发现、`.so.pkg` 物化 |

## Rust 侧接口草案

```rust
pub const PLUGIN_ABI_VERSION: u32 = 1;

#[repr(C)]
pub enum Phase { EarlyNative = 0, AfterModMain = 1 }

#[repr(C)]
pub struct PluginDesc {
    pub abi: u32,                       // 必须等于 PLUGIN_ABI_VERSION
    pub id: *const c_char,              // "core.vm" / "render.vbpool" …
    pub phase: Phase,
    pub priority: i32,                  // 小者先
    pub depends: *const *const c_char,  // 以 null 结尾；空表示无
    pub init: unsafe extern "C" fn(host: *mut HostAbi) -> bool,
    pub unload: Option<unsafe extern "C" fn()>,
}

// 宿主暴露给插件的全部能力（只增不改；v2 加字段，旧插件看 abi 自行决定）
#[repr(C)]
pub struct HostAbi {
    pub abi: u32,
    pub is_client: bool,
    // 服务表
    pub register_service: unsafe extern "C" fn(name: *const c_char, p: *mut c_void) -> bool,
    pub get_service: unsafe extern "C" fn(name: *const c_char) -> *mut c_void,
    // 配置（只读视图）
    pub config_bool: unsafe extern "C" fn(key: *const c_char, out: *mut bool) -> bool,
    pub config_str: unsafe extern "C" fn(key: *const c_char, buf: *mut c_char, len: usize) -> usize,
    // 日志
    pub log: unsafe extern "C" fn(level: u32, msg: *const c_char),
    // Hook 支撑：拿一个 ±2GB 内的中继槽（FastHook 需要）
    pub alloc_relay: unsafe extern "C" fn(size: usize) -> *mut c_void,
}

// 静态注册（现在）：
//   每个 crate 导出一个 &'static [PluginDesc]，宿主按 phase/priority 排序后 init。
// 动态注册（以后）：
//   宿主 dlopen 后 dlsym("ds_plugin_desc_v1")，拿到同一个结构体指针；
//   因为接口已是 C ABI + 版本号，以后加动态加载**不需要**动插件代码。
```

## 阶段与顺序（现在就定死，避免以后改）

```
0  L0 core      注入、配置、日志、崩溃护栏、alloc shim      （不是插件）
1  core.vm      VM 替换：签名 → ReplaceApis（一次，不热切换）  （我们编进宿主，但按插件接口写）
2  EarlyNative  以后的原生插件（渲染/网络/存档…）
3  AfterModMain 以后的 Lua 面插件（需要 mod 环境，第二阶段才有）
```

> 与上游的差异：上游 `core.vm` 是可选的 `plugin_core_vm.so`，且要在 `refresh_cascade_after_plugins()` 之后跑。我们把它**编进宿主**、在 EarlyNative 之前跑，因为它就是本项目的主功能。

## 现在就必须发布的服务名（即使没有插件消费者）

| 服务 | 谁用 | 说明 |
|---|---|---|
| `ds_lua_puc51_dump` | VM 侧 `lj_ds_puc_dump` 槽 | `string.dump` 出 PUC 5.1 字节码的唯一来源 |
| `ds_core_vm_get_game_lua_context` | 以后的原生插件 | 拿 Lua API 表（`GameLuaContext&` 等价物） |
| `ds_register_lua_event_listener` | 以后需要 Lua 事件的插件 | 注册回调 |
| `ds_alloc_relay` | FastHook 使用者 | 中继页分配（防止插件各自 mmap 到远处） |

## 验收（"留接口"这件事怎么算做完）

```
① 宿主启动时按 phase/priority 遍历一个空的静态注册表，日志打印 "plugins: 0 registered"
   —— 说明遍历与阶段机制在跑，只是没有插件
② 服务表有上述 4 个名字，get/register 双向可用（自测用假插件验证）
③ 把 core.vm 当成第一个 PluginDesc 注册进去（init 里做 ReplaceApis）
   —— 证明接口能承载我们自己最重的那个模块；做不到就说明接口设计错了
④ `cargo test` 里有一个 `fake_plugin` 用例：注册 → 取服务 → 阶段顺序断言
```

## 后续要加插件时，缺的都是"外围"

```
· 动态加载：dlopen + dlsym("ds_plugin_desc_v1") + 路径搜索（照上游 PluginPath/PackagedModule）
· 配置：OptionSchema（键/类型/默认值/允许来源）+ modinfo 解析 + 存档/env 级联
· 门禁：depends / conflicts / can_load(平台) / priority 冲突检测
· mod 侧：Lua 插件包 + 游戏内管理 UI
⇒ 这些都不需要改 PluginDesc/HostAbi 的 ABI，只在宿主侧加实现
```
