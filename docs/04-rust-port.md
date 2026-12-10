# 04 · Rust 复刻蓝图

## 原则

1. **照抄分层，不照抄实现**：上游的价值在"哪一层负责什么、层间只有哪几个符号"，不在它的 C++ 写法。
2. **第一阶段只做 Linux x64 专服**（`dontstarve_dedicated_server_nullrenderer_x64`，master/caves 两进程）：
   VM 替换 + 兼容层，其余业务插件不接。**不做客户端**（见 `docs/00-positioning.md`）。
3. **签名数据必须自己生成**：偏移是"游戏版本 + 平台 + 角色"的函数，不能抄上游的 JSON（它对应 763928 一类的特定 build）；
   我们只做 Linux 专服，签名库也只产 `signatures_server.json`。

## 分层映射

| 上游层 | 上游实现 | Rust 侧 |
|---|---|---|
| L2 壳 | **Windows**：AheadLib 代理 `winmm.dll`（不适用，我们不做客户端）<br>**Linux**：`LD_PRELOAD=./lib64/libInjector.so` 的 stub | **Rust cdylib stub**（`dstjit-shim`）：`.init_array` 里 `dlopen` 真身 + 调 `HookStartupEntry`；Linux 不需要导出转发，因此不需要 C 壳 |
| L3 宿主 L0 | `DontStarveInjector.dll` | `dstjit-host`（cdylib，Rust）：`HookStartupEntry` 导出、`Inject()` 编排 |
| 签名/重定位 | `FunctionRelocation` + `SignatureProvider`（capstone） | `dstjit-sig`：自写 pattern 扫描（wildcard + 模块基址偏移）；辅助校验用 `iced-x86`，不引入 capstone |
| Hook | frida-gum + 自研 `FastHook`（5B `E9` + 中继页池） | `dstjit-hook`：优先 `retour::DynamicDetour`（自带 padding 检查/中继），不足处自己实现 5B `E9` + 近地址 relay（x64 相对跳转只能 ±2GB，必须分配 relay 页——上游也是这么做的） |
| 模块/内存 | Gum `gum_module_*` | `windows` crate（`VirtualProtect`/`VirtualAlloc`）+ `libloading` + 自写 PE 导出枚举 |
| 插件系统 | `IPlugin` + `PluginHost` + `DynamicPluginLoader` | **第一阶段不做**；预留 `trait Plugin` + 服务表（`HashMap<&'static str, *mut c_void>`）即可 |
| 配置 | 级联 modinfo→json→存档→env | `serde` + 与上游 JSON 键名兼容（`LuaVmType`/`DisableJITWhenServer`…） |
| 日志 | spdlog | `tracing` + `tracing-appender`（滚动文件），级别支持 env/cmd |
| VM | 自家 luajit fork（`fesily/luajit` branch `dontstarve`，含 PUC 桥/`registry2`） | 需要**同一份补丁集**：vendor 上游 luajit fork 或自建；Rust 通过 C ABI（`lua_*`/`luaL_*`）调用 |
| Mod 层 | `Mod/modmain.lua` + surface | 第一阶段不改 mod：仍用上游的 `Mod/`（Apache-2.0）或自写最小 mod |

## 第一阶段（MVP）范围与验收

```
范围：**Linux x64 专服**（`dontstarve_dedicated_server_nullrenderer_x64`，master/caves 两进程）；
      **不做客户端**；把 PUC 5.1 换成 LuaJIT，跑通"起服 + 世界生成 + 稳定运行 10 分钟"
不做：**插件系统**（PluginHost/DynamicPluginLoader/schema/服务表/14 个插件）、Windows/macOS、mod 授权视图
验收（按顺序，每步都要真机日志）：
  ① 壳装进 bin64，进程启动 → boot log 有 "installed injector startup hook"
  ② ../data 触发 → host 日志 "Inject start: isClient=true"
  ③ 签名解析出 lua_module 基址 + N 个 Lua API 偏移（N 与预期一致）
  ④ 每个 API 的 detour 安装成功（打印 site/field/target）
  ⑤ 游戏建 state 时走 CreateLuaStateForCurrentVm → 日志显示 VM=jit
  ⑥ 日志出现 `World generated`；Lua 侧 `jit.version` 可读
  ⑦ 连续运行 10 分钟无崩溃、无 MOD ERROR；tick p99 与 PUC 基线对比有改善
```

## 关键技术难点（按风险排序）

| # | 难点 | 为什么难 | 建议 |
|---|---|---|---|
| 1 | **签名偏移自产** | 每个游戏 build 都变；上游用"带符号的 macOS 二进制"引导 | 先做只支持**一个**目标 build；用 `iced-x86` 做"函数指纹"（prologue 字节 + 调用图邻接），不要只匹配裸字节 |
| 2 | **短函数 detour** | 5B `E9` 需要 ≥5 字节空间；x64 relay 要在 ±2GB 内分配 | 用 `retour` 验证 padding，失败落"中继页池"（照上游思路：一次性 `VirtualAlloc` 64KB，按页切块） |
| 3 | **VM anchor 语义** | `lua_newstate` 只装一次、跨 VM 切换保留并在槽里换 trampoline | 结构体里存 `anchor: AtomicPtr` 与 `native_new_state: AtomicPtr`；切换 VM 只换非 anchor 的钩子 |
| 4 | **PUC 5.1 字节码桥** | `string.dump` 必须仍产出 5.1 字节码，否则加密 mod 全挂 | LuaJIT 侧要打 `lj_ds_puc_dump` 补丁，Rust 侧提供 dump 服务；**这条不做就等于放弃加密 mod** |
| 5 | **ABI 完全对齐** | 游戏的 Lua 5.1 是静态编进 luamodule，`lua_State*` 结构不透明但所有 API 必须同签名 | 只用 C ABI 函数指针，绝不在 Rust 侧假设 `lua_State` 布局 |
| 6 | **时机** | `../data` 早于脚本、晚于引擎初始化 | 照抄；再加 `check_crash` 与"只注入一次"原子保护 |
| 7 | **法律/发布** | 上游 Apache-2.0；但签名偏移与常量是逆向产物 | 代码可开源，签名数据按版本单独发；不打包游戏文件 |

## 建议的 crate 结构

```
DST-luaJIT-rs/
├ Cargo.toml            workspace
├ crates/
│  ├ dstjit-shim/       # Linux LD_PRELOAD 壳（dlopen 真身 + 调 HookStartupEntry）
│  ├ dstjit-host/       # cdylib：Inject() 编排、HookStartupEntry、配置级联、日志
│  ├ dstjit-sig/        # 签名库：pattern 扫描、模块枚举、偏移解析、JSON 读写
│  ├ dstjit-hook/       # detour：DynamicDetour 封装 + relay 池 + Revert/重复安装语义
│  ├ dstjit-vm/         # VM 分派：API 表(PUC/JIT 两套)、CreateLuaStateForCurrentVm、anchor
│  └ dstjit-cli/        # 离线工具：对目标 exe/dll 生成签名库、验证偏移
└ docs/                # 本目录
```

## 与上游的行为对齐点（务必一致，否则 mod 会炸）

1. `string.dump` 返回真 PUC 5.1 字节码（不是 LuaJIT 字节码）；
2. 游戏 `GLOBAL.jit` 等扩展名**默认不可见**（scrub），只有声明 `luajit_compatible` 的 mod 通过授权视图拿到；
3. `require("ffi")` 等在非授权 mod 里必须报 stock 错误（`module 'ffi' not found`）；
4. 受保护 mod 的 `load(reader)` 首调 EOF 时 reader 被调 **两次**（PUC 行为），LuaJIT 只调一次——必须补一次。

> 2/3/4 三条在复刻第一阶段可以不做（先让游戏起来），但一旦要支持 mod 就必须做，否则"能跑但 mod 挂"。

## 下一步（建议）

1. 先写 `dstjit-cli`：输入 `dontstarve_steam_x64.exe` + 我们的目标 `luamodule`，输出"Lua API 名 → RVA"的 JSON（对照上游 `Mod/signatures_client.json` 的键名）。
2. 再写 `dstjit-hook` 的最小 detour + 一组自测（对一个自身函数做 detour，验证 5B/relay/短函数三种情况）。
3. 最后拼 `dstjit-host` 的 `Inject()` 九步，先只做 1/2/6/7/9 五步（够触发 VM 替换）。


---

## 多 VM 语义（上游是"并存 + 按 state 选择"，不是"卸载 PUC"）

`GameLuaType`（`plugins/plugin_core_vm/GameLuaType.hpp:6-10`）一共四个可用值：

| 值 | 含义 | 实现来源 |
|---|---|---|
| `game` | 游戏**自带**的 PUC Lua 5.1（静态编在 luamodule 里） | 游戏本体，经 trampoline 直调 |
| `_51` | 注入器自带的一份 PUC 5.1 共享库 | 注入器加载的 .so/.dll |
| `jit` | LuaJIT | 注入器加载的 LuaJIT .so |
| `jit_gen` | LuaJIT 的 generation-GC 变体 | 同上，不同产物 |
| `unknown` | 初始态 | — |

关键结论：

1. **替换粒度是"每个 lua_State"**，不是进程级全局：`CreateLuaStateForCurrentVm`（`VmSwitch.cpp:241`）在建 state 那一刻选 VM；`jit` 走 LuaJIT 的 `_luaL_newstate`，`game` 走 `native_new_state()`（游戏原函数的 trampoline）。
2. **PUC 永远在进程里**：它的代码没被卸载、trampoline 一直有效，因此 `DS_LUAJIT_set_vm_type("game")`（`VmSwitch.cpp:319`）能把下一次 state 切回原版 —— 这是"并存"，不是"替换掉就回不去"。
3. **运行期热切换**：`ApplyPendingVmType`（`:293-313`）先把旧 VM 的 API 钩子 `ResetApis` 全撤（撤不干净就拒绝切换并记 error），再 `ApplyVmType` + `ReinitializeCurrentVm` 重建 state。
4. **服务端/CI 可整体不碰 VM**：`DisableJITWhenServer` 或 `DS_LUAJIT_FORCE_DISABLE_VM=1` 时 `ForceRunSignatureAndReplace` 直接软跳过（`CoreVmBootstrap.cpp:181-197`）—— 一个 Lua 钩子都不装，游戏跑原版 VM。
5. 因此上游的自我定位是 **"VM 可切换的运行时"**，不是"LuaJIT 编译器替换器"。它的复杂度（四套 ctx、anchor 保留语义、切换回滚）全来自这一条。

### 我们怎么取舍

```
第一阶段：只实现 `jit` 与 `game` 两种，默认 `jit`。
  理由：`_51` 只在上游做"能否回退到自带的 5.1"实验时需要；`jit_gen` 是 GC 变体，
  与本阶段目标（先跑起来）无关。
必须现在就保留的：
  · anchor（lua_newstate）只装一次、跨切换保留、trampoline 缓存 —— 否则回退 `game` 就崩
  · 切换前 ResetApis 全撤 + 撤不干净就拒绝切换
  · 一个"禁用 VM 路径"的开关（等价 DisableJITWhenServer），默认在专服用
```


---

## 上游为什么做双 VM（文档原文 + 代码锚）

不是为了"省一次卸载"。四条理由，每条都有出处：

| # | 理由 | 证据 |
|---|---|---|
| 1 | **VM 是可选路径**：注入器与"大多数原生插件"不该因为 VM 没就绪就整体失败 | `docs/superpowers/specs/2026-08-04-core-vm-plugin-design.md:1-40`：B1「No VM ⇒ inject must abort」被列为**错误假设**；产品模型是 `Inject always: gum, config, plugin host, feature plugins` / `Optional: lua51 probe + signature + ReplaceLuaModule` |
| 2 | **纯 VM 库缺失时自动降级到游戏内置 PUC** | `VmSwitch.cpp:212-215`：`// Pure VM lib missing — degrade to embedded game Lua (spec M8)`，随后 `ApplyVmType(GameLuaType::game, …)` |
| 3 | **配置丢失时的兜底**：`LuaVmType` 被当未知键丢弃 → 库名空串 → `LoadLuaModule` 失败 → 降级到游戏默认 VM（否则专用服每次冷启动多跑约 55 秒原版 Lua） | `CHANGELOG.md:131`（整条复盘） |
| 4 | **PUC 是验收基线**：同一 mod 在 `lua_vm_type=game` 与 `jit` 下对比 reader 调用次数/字节码行为 | `docs/dst-protected-mod-luajit-masking.md:8.3`（PUC=2 次、LuaJIT raw=1 次、VM 宏=2 次） |

另有两条运营理由：专服可 `DisableJITWhenServer` 完全不装钩子；`_51`/`jit_gen` 用于"自带 PUC 回退"与 GC 变体实验。

## 上游如何接管 VM（三步，全部是"钩函数体"而不是"换指针"）

```
① 枚举接管面：gum_module_enumerate_exports(游戏 luamodule)
   过滤 is_lua_signature_export() = name 以 lua_ / luaL_ / luaopen_ 开头
   （DontStarveSignature.cpp:40-42, :58-72）
② 为每个导出生成签名（按 build，存 JSON）：偏移相对 lua_module 基址
   SignatureUpdater::create_or_update（plugin_core_vm.cpp:189）
③ 运行期逐个改写：
   FastHook::Install(interceptor, *api, newaddr, &original)
   · *api  = 游戏导出槽里的函数指针字段
   · 钩的是该地址的**函数体入口**（5 字节 E9 + 中继页），所以"直调"与"经指针调"都会落到我们
   · *api 事后被写回 trampoline，供"要调原生"时绕开自己
   · lua_newstate 是 anchor：只装一次、跨 VM 切换不拆、trampoline 缓存为 native_new_state
   （GameLuaContextGame.cpp:380-437）
④ state 创建分流：CreateLuaStateForCurrentVm → jit 走 LuaJIT luaL_newstate / game 走 trampoline
   （VmSwitch.cpp:241；ReinitializeCurrentVm 见 :201-240：LoadLuaModule → LoadAllInterfaces
    → LoadMyLuaApi → ReplaceApis → HotfixApis）
```

## 「能否完全接管 Lua 运行时」——能，边界要说清

**能接管的部分（上游已做到）**

- 每一个 `lua_State` 都由我们创建：只要 `lua_newstate` anchor 在，游戏拿到的 state 一定是 LuaJIT 的；
- 所有 `lua_*` / `luaL_*` / `luaopen_*` 调用（引擎→Lua、Lua→C→再调 Lua）都经过我们的分派，因为钩的是**函数体**而不是导出槽指针；
- 于是 PUC 的代码虽在进程里，但在这条 state 上**不会被执行**——它只剩 trampoline。

**接管不到、也不该追求的三处**

| 边界 | 为什么 | 影响 |
|---|---|---|
| 游戏内部**静态/内联**函数（不经导出表的那些） | 签名扫的是导出表；内部静态函数没有导出名 | 只要 state 是 JIT 的，这些函数本来就不参与；但若游戏有"直接用 PUC 内部结构"的代码，会踩到布局差异 |
| **结构体布局**（`lua_State` / `CallInfo` / `global_State`） | LuaJIT 与 PUC 5.1 只在 C API 层兼容，内部布局不同 | 任何直接碰内部的代码（部分第三方 C 模块、`debug` 扩展、`string.dump` 的二进制格式）必须按 PUC 语义模拟——上游用 `registry2`、PUC 字节码桥、`debug` 兼容层来补 |
| **已编译的 C 模块**（`luaopen_*`） | 它们是按 PUC 5.1 头编译的 | LuaJIT 的 5.1 C API 兼容，但 `luaL_register`/`luaL_openlib`、userdata metatable 名等有差异，需要逐项验证 |

**结论（对我们的复刻）**

- 目标应当是「**API 级完全接管 + 每个 state 都是我们的**」，这既是上游现状，也是可验证的（日志里 `vm=jit`，且没有任何 PUC state 被创建）；
- 不要追求"把 PUC 从进程里赶走"：它静态编在游戏里，赶不走；赶走了反而失去降级与对照能力；
- 我们的额外收益：Linux 上 `LD_PRELOAD` 已经让我们在进程里，不需要 winmm 那套；只要 `lua_newstate` 与导出表这两处做对，接管率与上游同级。


---

## 决策记录（2026-12-10，所有者）

```
① 接管级别：**API 级完全接管** —— 每个 lua_State 都由我们的 VM 创建，所有
   lua_/luaL_/luaopen_ 流量经我们分派（钩函数体，不是只换导出槽指针）。
② 保留 PUC 开关，但**不做热切换** —— 启动时按配置二选一（jit / game），
   运行期不再切。上游的 vmSwitchCoordinator / ApplyPendingVmType /
   切换前 ResetApis 回滚 / HotfixApis 二次安装 这一整套可以删掉。
③ 平台：Linux x64；
④ 范围：**VM 替换 + 兼容层**（04 §A/B 两块），渲染/网络/存档等业务插件不做；
⑤ 插件系统：**留接口、暂不实现** —— 接口与验收见 [06-plugin-interface.md](06-plugin-interface.md)。
```

**不做热切换带来的简化（可直接落到实现）**

| 上游为此付出的 | 我们可以省掉 |
|---|---|
| `vmSwitchCoordinator` + `hasPendingSwitch` + `GetNextVmType` | 不需要 pending 态 |
| 切换前 `ResetApis` 全撤、撤不干净就拒绝切换（`VmSwitch.cpp:293-313`） | 只在启动装一次，永不撤 |
| `lua_newstate` anchor 必须"跨切换保留并刷新 trampoline"（`GameLuaContextGame.cpp:392-410`） | anchor 仍需要（决定 state 由谁建），但**只装一次、语义单一** |
| `HotfixApis` 在每次切换后重装 | 启动时做一次 |
| 四套 ctx（`_51`/`jit`/`jit_gen`/`game`）+ 各自的 API 表 | 只保留 `jit` 与 `game` 两套 |

保留必须做的：启动时读配置 → 选 VM → `LoadLuaModule` → `LoadAllInterfaces` → `ReplaceApis`（一次）→ 结束；配置值非法/库缺失 → 整进程按 `game` 跑（等价上游 degrade）。

## VM 之外的其它功能（上游全清单，按是否进我们范围分档）

### A. 运行时兼容层（与我们同一条链，建议纳入）

| 功能 | 说明 | 锚 |
|---|---|---|
| **PUC 5.1 字节码桥** | `string.dump` 仍返回**真 5.1 字节码**（`lj_ds_puc_dump` 服务）；缺它 = 加密 mod 全挂 | L0 `register_service("ds_lua_puc51_dump")`（`DontStarveInjector.cpp:390`）+ VM 侧槽 |
| **PUC 语义精修** | 受保护 mod 的 `load(reader)` 首调 EOF 时 reader 必须被调**两次**（PUC 行为） | `LJ_DS_PUC51_LOAD_EOF_RETRY`（`docs/dst-protected-mod-luajit-masking.md`） |
| **mod 能力授权** | 引擎 `GLOBAL.jit/ffi/bit` 默认 scrub；只有声明 `luajit_compatible` 的 mod 拿到私有副本；私有第二 registry 隔离注入器状态 | `scripts/luajit_surface.lua`(801) + `registry2` |
| **加密 mod 兼容** | 路线图项"完全兼容加密mod"（436/500）；当前已能让 Xuaner 类自校验壳跑到 `Sim paused` | `docs/dst-protected-mod-luajit-masking.md` |
| **dump_lua_mods** | 把 mod 的 chunk 落盘（`../mods/<mod>/<file>` → `dumped_lua_mods/`，其余 → `thunk.lua`） | `CHANGELOG.md:270` |
| **强制启用本 mod** | `force_enable_mod.lua`：即使 mod 菜单里没开也生效 | `Mod/force_enable_mod.lua` + `AlwaysEnableMod` |

### B. 进程/宿主基建（Linux 上多数要保留）

| 功能 | 说明 | 锚 |
|---|---|---|
| **mimalloc 全局替换** | 进程级把 CRT 分配器换成 mimalloc；Linux 改 ELF GOT | CHANGELOG「全局分配切换到 mimalloc」 |
| **崩溃护栏** | `check_crash()` + sentinel：上次崩过就本次跳过注入（防连环崩） | `DontStarveInjector.cpp:353`、`unsafedata::allow_inject` |
| **配置级联** | modinfo → json → 存档 → env/cmd；VM 三键（`LuaVmType`/`EnabledGenGC`/`DisableJITWhenServer`） | `ConfigSchema.hpp`、`plugin_core_vm.cpp:220-261` |
| **Steam/工坊目录** | `-ugc_directory` → UGC 回调 → `workshop/content/322330` | `sdk/steam/Workshop.cpp` |
| **IO 劫持** | 让引擎从散文件/工坊目录读脚本（`gameio.cpp` 431 行，zip + 路径 + 加密 mod） | `plugins/plugin_core_vm/io/gameio.cpp` |
| **禁用 scripts.zip** | 把 `"DEV=databundles/scripts.zip"` 就地改写为 `script1.zip`，强制走散文件 | `DontStarveInjector.cpp:253-262` |
| **诊断** | boot log、`DS_LUAJIT_SHELL_MODE`、等调试器、日志级别覆盖 | `winmm.cpp:470-476`、`DontStarveInjector.cpp:317-330` |

### C. 性能类插件（本项目不做，列出以免误以为是 VM 的一部分）

```
render.angle      ANGLE/GLES 渲染后端
render.vbpool     顶点缓冲池（省 glGenBuffers，issue #54 修过内存泄漏）
render.shadow     阴影太阳驱动（World state → 原生光照）+ SilhouetteBatch 轮廓合批（2,732 行）
debug.profiler    Tracy / FrameProfiler / FullGC / FrameGC（多线程并发 GC，减 stop-world）
fps.render        目标帧率：改写"笔记本模式"帧时间四常量（1/30、1/60、30、60）
jit.tailcall      5.1 尾调用语义修正（Lua 面）
```

### D. 网络类插件（本项目不做）

```
network.rpc     RakNet RPC4::Signal / 可靠性层 / NetworkComponentReplica3 构造加固
network.stats   客户端 ping / 流量解码（ClientPingDecode 911 行）
network.sim     延迟/抖动/丢包注入（客户端侧，DS_LUAJIT_net_sim_*）
network.entity  实体 RPC 的 Lua 面（硬依赖 network.rpc）
```

### E. 服务端/存档（本项目不做，但 lagcomp 的结论对我们有参考）

```
sim.lagcomp  服务器位置外推（DS_LUAJIT_lag_comp_* + entity_get_raw_ptr，Win x64）
save.fork    存档 fork：DS_LUAJIT_fork_save / exit / cleanup / wait / poll
专服          master/caves 分进程日志、DisableJITWhenServer（VM 路径整条跳过）
```

### F. 工程设施（我们保留"签名 + Hook"两件，其余不做）

```
插件系统       PluginHost / DynamicPluginLoader / OptionSchema / 服务表 / 游戏内插件管理 UI(753 行)
签名体系       签名 DB + create_or_update + 软匹配 + FDE/PE 函数范围锚
FastHook       5B E9 直跳 + 近地址中继页池（进程内一份）
安装器         一行安装、渠道/PR/tag、Steam 定位、杀进程询问、装后自检
```


---

## 附：「不做」的那些，上游确实做了（LOC 实测，2026-12-10）

| 功能 | 上游代码量 | 备注 |
|---|---|---|
| `render.angle` | 937 行 | ANGLE/GLES 后端（Win 客户端） |
| `render.vbpool` | 858 行 | 顶点缓冲池；issue #54 的泄漏修复带 18 cases / 4,052,937 assertions |
| `render.shadow` | 4,755 行（`SilhouetteBatch.cpp` 2,732）+ Lua 241 行 | 阴影太阳驱动 + 轮廓合批 |
| `network.rpc` | 585 行 + Lua 203 行 | RPC4::Signal / 可靠性层 / Replica3 构造加固 |
| `network.stats` | 1,585 行 | 客户端 ping/流量解码（`ClientPingDecode.cpp` 911 行） |
| `network.sim` | 692 行 + Lua 182 行 | 延迟/抖动/丢包注入，`DS_LUAJIT_net_sim_*` |
| `network.tick` | 252 行 | 我上一版清单漏了它：id = `network.tick`，`DS_LUAJIT_replace_network_tick` |
| `network.entity` | 仅 Lua 面（`Mod/plugins/network_entity.lua`） | 硬依赖 `network.rpc` |
| `save.fork` | 441 行 + Lua 250 行 | `DS_LUAJIT_fork_save/exit/cleanup/wait/poll` |
| `sim.lagcomp` | 264 行 + Lua 239 行 | 服务器位置外推（Win x64） |
| `fps.render` | 361 行 + Lua 82 行 | 改写"笔记本模式"帧时间四常量（1/30、1/60、30、60） |
| `jit.tailcall` | Lua 面 | 5.1 尾调用语义修正 |
| 插件管理 UI | `plugin_manager` 3,967 行 + `plugin_manager_screen.lua` 753 行 | 游戏内界面 |
| 安装器 | `install.ps1` 33.8 KB / `install.sh` 16.8 KB + `Mod/install*.{bat,sh}` | 一行安装、渠道/PR/tag、Steam 定位、自检 |

测试面：`tests/plugin` 54 文件、`tests/performance` 37、`tests/function_relocation` 28、`tests/plugin_client` 7、`tests/plugin_server` 4。

尚未完成（README「计划」）：完全兼容加密 mod（436/500）、加密插件（未开工）、多线程并发 GC（500/500，对应 `debug.profiler` 的 FrameGC/FullGC）、Switch/Android（未开工）、DS（Don't Starve）本体支持全部未做。


---

## 附二：这些功能提供给谁（应用面）

| 用户 | 拿到的 | 上游界面原话 / 证据 |
|---|---|---|
| **普通玩家** | 整体更快、卡顿更少 | README：「替换游戏底层虚拟机为LUAJIT,加速整个游戏」 |
| | 帧率可控 | `fps.render` 选项「渲染帧率」30/60/90/120/144/165/200/240 + off |
| | 阴影可选 | `render.shadow`「Sun-driven engine DynamicShadow (ellipse)」On/Off |
| | 老驱动/集显能进游戏 | `render.angle`（ANGLE 后端，绕开 OpenGL 驱动问题） |
| | 实体多时不掉帧 | `render.vbpool`（顶点缓冲池，AlwaysOn） |
| | **mod 生态不缩水** | 兼容层：加密 mod / 受保护 mod 在 LuaJIT 下仍能跑（README「完全兼容加密mod」436/500） |
| **服主** | 专服更稳、tick 更顺 | `debug.profiler`：「禁用强制完全gc,仅gc小部分 —— 更大内存占用, 缓解偶发卡顿」「帧间gc 见缝插针地gc」 |
| | 存档不卡主循环、可快照 | `save.fork`：「Dedicated-server fork save path」 |
| | 命中判定更贴近玩家所见 | `sim.lagcomp`：「Master-sim lag compensation」（`docs/lag-compensation.md` 的"服务器用最后确认位置判定"问题） |
| | 网络可观测 | `network.stats`：「客户端延迟(每客户端RTT) —— 从引擎读取往返延迟并暴露给 Lua」 |
| | 带宽/响应可调 | `network.tick`：`DS_LUAJIT_replace_network_tick` |
| **mod 作者** | 性能分析 | `debug.profiler`：「ProfilerJit.start / ProfilerJit.stop」「Detailed Sampling Mode / Origin Sampling Mode」「EnableTracy」 |
| | 拿到每个客户端的 RTT | `network.stats` 暴露给 Lua |
| | 清楚 JIT 下能干什么 | 能力授权：声明 `luajit_compatible` 才拿到 `jit/ffi/bit` |
| **测试/自用** | 模拟恶劣网络 | `network.sim`：「模拟网络延迟/抖动/丢包（仅客户端，仅 Win x64）」 |
| | 一键装/卸 | `install.ps1` / `install.sh`（渠道、PR、tag、Steam 定位、装后自检） |

一句话：**上游卖的是"平台"**——同一个注入器上挂不同插件，分别对玩家（帧率/兼容）、服主（稳定性/存档/命中）、mod 作者（分析/能力）三类人交付；VM 替换只是其中"最普惠"的那一条。
