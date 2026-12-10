# 02 · 模块层级与职责

## 依赖总图

```
                        ┌──────────────── Mod/modmain.lua (Lua, 920 行)
                        │   └ Mod/scripts/{luajit_env_bootstrap, luajit_env_runtime,
                        │        luajit_surface, plugin_manager_screen}.lua
                        │   └ Mod/plugins/{init,host,jit_runtime,jit_tailcall,network_entity,
                        │        gc_policy,package_load,discover_external}.lua
                        ▼
  [L0] DontStarveInjector.dll ──服务表/配置/schema──► [plugins/plugin_*.dll]
       │  Inject() 编排                                   ├ core.vm  ← VM 替换（唯一有权改 Lua 的）
       │  PluginHost / DynamicPluginLoader                 ├ render.angle / render.vbpool / render.shadow
       │  function_relocation / SignatureProvider          ├ network.rpc / network.stats / network.sim
       │  sdk/steam / unsafedata / config                 ├ save.fork / sim.lagcomp
       │  util/{FastHook,inlinehook,…}                     ├ debug.profiler / plugin.manager / plugin.dummy
       ▼                                                    ▼
  [L2] Winmm.dll / libInjector.so (壳)  ──LoadLibrary──► 上面的 L0（只调 HookStartupEntry）
       ▼
  [L1] 游戏本体 luamodule(PUC 5.1)、RakNet、SDL2、Bullet、OpenGL
```

## L0 宿主（`src/DontStarveInjector/`，41,200 行）

| 子目录/文件 | 职责 | 对外面 |
|---|---|---|
| `DontStarveInjector.cpp` (674) | 入口：`Inject()`、`HookStartupEntry`、`chdir`/`SetCurrentDirectoryW` 钩子、alloc shim 安装 | 导出 `HookStartupEntry`、`DS_LUAJIT_*` |
| `loader/` (1,363) | shell：`winmm.cpp`(498) AheadLib 代理、`winmm_main.cpp`(54)、`injector_stub.cpp`(36 POSIX)、`bootstrap/InjectorBootstrap.cpp`(725) 真身定位与加载 | 无（进程入口） |
| `core/` | `PluginHost`(685) 插件注册/解析/阶段、`DynamicPluginLoader`(492)、`CoreVmBootstrap`(242)、`PluginPath`(324)、`PluginModuleAbi.hpp`、`PrivateLuaRegistry`、`LuaPucDumpService`、`GameInjectorLuaRegistry`、`PluginConfigBridge`、`EnabledDstMods`、`alloc/`(mimalloc shim) | `IPlugin` ABI、服务表、OptionSchema |
| `SignatureProvider/` (1,664) | 签名扫描/缓存/执行（`SignatureRunner`/`SignatureScan`/`SignatureCache`） | `ds::sig::*` |
| `FunctionRelocation/` (6,091) | 签名 → 目标 VA 的软匹配与重定位（`Signature.cpp` 1,609、`ScanCtx.cpp` 826） | `function_relocation::*` |
| `util/` | `FastHook`(5B 直跳 + 中继页池)、`inlinehook`、`PersistentString`、`lua_io2`、`lua51_object`、`Unsafedata`、`platform` | 全 L0/插件共用 |
| `sdk/steam/` | Steam 身份、工坊目录（UGC017/016 回调、`-ugc_directory` 优先级） | `DS_LUAJIT_get_workshop_dir` |
| `profiler.cpp` (753) | 帧剖析（Tracy 接入） | 插件 `debug.profiler` |

## L4 原生插件（`src/DontStarveInjector/plugins/`，14 个）

按 `docs/plugin-system.md` §6.1 的注册表（id / 载入阶段 / 优先级 / 开关 / 平台）：

| id | 目录 | 功能 | 阶段 | prio | 开关 |
|---|---|---|---|---:|---|
| `core.vm` | plugin_core_vm (2,9k+) | **VM 替换**：签名 → FastHook 改写 Lua API → state 分派 | EarlyNative | 10 | AlwaysOn（可选 DLL） |
| `render.vbpool` | plugin_render_vbpool | 顶点缓冲池复用 | EarlyNative | 36 | `EnableVBPool`，Win |
| `render.shadow` | plugin_render_shadow (含 SilhouetteBatch.cpp 2,732) | 阴影太阳驱动 + 轮廓批处理 | EarlyNative+AfterModMain | 35 | AlwaysOn，Win |
| `render.angle` | plugin_render_angle (722+) | ANGLE/GLES 渲染后端 | EarlyNative | 30 | AlwaysOn，Win |
| `network.rpc` | plugin_network_rpc | RakNet RPC4/可靠性层加固 | EarlyNative | 40 | `NetworkOpt` |
| `network.stats` | plugin_network_stats (含 ClientPingDecode 911) | 客户端 ping/流量 | EarlyNative | 42 | `EnableClientPing`，x64 |
| `network.sim` | plugin_network_sim | 延迟/丢包注入（客户端侧） | EarlyNative | 60 | `EnableNetSim`，Win |
| `save.fork` | plugin_save_fork | 存档 fork | EarlyNative | 60 | `EnableForkSave` |
| `sim.lagcomp` | plugin_sim_lagcomp | 服务器延迟补偿（位置外推） | EarlyNative | 60 | `EnableLagCompensation`，Win |
| `debug.profiler` | plugin_debug_profiler | Tracy / FrameProfiler / FullGC / FrameGC | EarlyNative | 20 | AlwaysOn 原生 |
| `plugin.manager` | plugin_manager (1,045+820) | 插件包管理 + 启动自检 | EarlyNative | 50 | AlwaysOn |
| `debug.dummy` | plugin_dummy | 管道验证空实现 | EarlyNative | 1000 | AlwaysOn |

## L5 Mod 层（`Mod/`）

| 文件 | 行数 | 职责 |
|---|---:|---|
| `modmain.lua` | 920 | 入口：配置、`AddGamePostInit`、注入器交接（`GameInjector.InitializeModEnvironment`）、按授权视图发放能力 |
| `scripts/luajit_env_bootstrap.lua` | 44 | 用 `kleiloadlua`+`setfenv` 显式加载、调原生交接、清真实 `GLOBAL.GameInjector` |
| `scripts/luajit_env_runtime.lua` | 159 | 环境半部：api 表、surface、controller、`InitializeModMain` 钩子 |
| `scripts/luajit_surface.lua` | 801 | 对 mod 暴露的 LuaJIT 面（jit/bit/ffi/…）与 scrub 规则 |
| `scripts/plugin_manager_screen.lua` | 753 | 游戏内插件管理器 UI |
| `plugins/*.lua` | 8 个 | Lua 面插件（含硬依赖 `network.entity → network.rpc`） |
| `signatures_{client,server}.json`、`plugin_signatures_*.json` | — | 签名数据库（模块名 → 符号 → 偏移） |

## core.vm 内部层级（唯一碰 VM 的插件）

```
plugin_core_vm.cpp (300)         模块入口 + schema + 服务注册 + run_signature_and_replace (147)
├ signature_load/
│   ├ DontStarveSignature.cpp (1090)   游戏 Lua API 的签名定义与解析
│   ├ CoreVmSignatures.cpp (474)       core.vm.lua_module 锚点
│   └ SignatureJson.cpp (357)          签名 JSON 读写
├ game/
│   ├ ReplaceLuaModule.cpp (15)        ★ 替换入口：NoteGameLuaExport → CacheRuntimeSetup
│   │                                   → RequestVmType → ReinitializeCurrentVm
│   ├ GameLuaContext.cpp (702)         上下文基类 + API 表
│   ├ GameLuaContextGame.cpp (514)     ★ ReplaceApis/ResetApis：对游戏 Lua API 逐个 FastHook
│   ├ GameLuaContextJit.cpp / …51.cpp  两套 VM 的 API 表实现
│   ├ VmSwitch.cpp (326)               ★ VM 切换与 CreateLuaStateForCurrentVm (241)
│   ├ GameLuaContextGame.cpp:434       set_native_new_state（lua_newstate 的 trampoline）
│   └ GameDbgExports.cpp (359)         调试导出（GameDbg_luaL_* 名字空间）
├ injector/GameLuaModule.cpp (1311)    Lua 侧可见的注入 API（luaopen_GameInjector 等）
├ injector/GameInjectorApply.cpp (260) Lua→原生 FFI 调用桥（参数按 GiType 打包成 u64 槽）
└ io/gameio.cpp (431)                  文件 IO 劫持（mod 脚本读、加密 mod）
```

## 三个"层间接线"要点

1. **插件与宿主只通过三样东西说话**：`PluginHost`（注册/schema/阶段/服务表）、`ConfigView`（只读配置视图）、`RiskyInterface`（少数需 loong 生命周期的）。插件之间不相互 `dlsym`。
2. **core.vm 向其它插件暴露**：服务 `ds_core_vm_get_game_lua_context`（拿到 `GameLuaContext&`）、`ds_register_lua_event_listener`、`ds_lua_puc51_dump`（PUC 字节码桥，L0 发布）。其它网络/渲染插件靠它拿 `LuaApis` 才能回调 Lua。
3. **Lua 面通过 `GameInjector` 这个 Lua 表回到原生**：`GameInjector.Apply*` 等由 `GameLuaModule.cpp` 注册；`GameInjectorApply.cpp` 用 `GiType` 描述签名，按 argc 用 0..8 个 `u64` 参数直调原生函数。
