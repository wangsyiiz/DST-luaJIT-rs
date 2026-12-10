# 01 · 架构总览

## 五层

```
┌─ L5  Mod 层（Lua）         Mod/modmain.lua (920 行) + Mod/scripts/*.lua + Mod/plugins/*.lua
│                            职责：游戏内 UI（插件管理器界面）、配置项、mod 环境授权、JIT 运行期开关
├─ L4  插件层（可选，可全关） 14 个 plugin_*：core.vm / render.* / network.* / save.fork / sim.lagcomp / debug.profiler …
│                            两种形态：DynamicPluginLoader 载入的 plugin_*.dll（原生面）
│                                     + Mod/plugins 下的包（Lua 面），同一 id 双面
├─ L3  宿主层（L0，常开）      src/DontStarveInjector/：
│                            Inject() 编排、配置级联、PluginHost、签名注册表、Steam SDK、unsafedata
├─ L2  注入层（shell）         Windows: bin64/Winmm.dll 代理壳 (loader/winmm*)
│                            Linux:   lib64/libInjector.so stub (loader/injector_stub.cpp)
│                            职责：只做"把真身 LoadLibrary 进来 + 调用 HookStartupEntry"
└─ L1  进程（游戏本体）        dontstarve_steam_x64.exe / dontstarve_dedicated_server_nullrenderer_x64
                             自带的 luamodule（PUC Lua 5.1）+ RakNet + SDL2 + Bullet + OpenGL
```

L2 与 L3 的耦合面**只有一个导出**：`HookStartupEntry`（`DontStarveInjector.cpp:622` Windows / `:587` POSIX）。
L3 与 L4 的耦合面是 `IPlugin`（`core/PluginModuleAbi.hpp` / `PluginHost.hpp`）+ 服务表（`register_service`）。

## 启动时序（Windows）—— 仅参考，我们的目标平台是 Linux

```
1 游戏进程加载 bin64/Winmm.dll（本地目录优先于 system32）→ 是壳
2 壳 DllMain(DLL_PROCESS_ATTACH)                     loader/winmm.cpp:458
  ├ Load() → LoadLibrary(system32\winmm.dll)         loader/winmm.cpp:393
  ├ module_enumerate_exports(壳) → 每个导出 inline-hook 到真 winmm 同名函数
  │   （AheadLib_* 内部符号与 C++ mangle 跳过）        loader/winmm.cpp:414-455
  └ DontStarveInjectorStart()                         loader/winmm_main.cpp:34
      ├ wait_debugger()（可选 DS_LUAJIT_WAIT_DEBUGGER=1 时等调试器 attach）
      ├ ds::bootstrap::load_injector_hook_entry()      bootstrap/InjectorBootstrap.cpp:616
      │   ├ resolve_injector_module()：marker data/unsafedata/ds_luajit_injector.path
      │   │   → 否则扫 mods/* 与 workshop/content/322330/*      (:521 / :314)
      │   ├ LoadLibraryExW(真身, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|…)
      │   └ GetProcAddress("HookStartupEntry")
      └ hook_startup_entry() → 真身里装 SetCurrentDirectoryW 钩子
3 游戏启动调用 SetCurrentDirectoryW(L"../data")
   → 钩子命中 → inject_from_startup_entry()          DontStarveInjector.cpp:598/615
   → Inject(is_client_mode)                            DontStarveInjector.cpp:276
```

**为什么是 `"../data"`**：游戏从 `bin64/` 启动后切到 `../data` 读脚本，这是"Lua 还没起来"的确定性时刻；比 `DllMain` 早太多会拿不到游戏模块与配置，比 `main` 晚会被脚本加载抢跑。

## 启动时序（Linux/macOS）

```
1 启动脚本 export LD_PRELOAD=./lib64/libInjector.so（install_linux.sh:228）
2 该 .so 是 stub：静态初始化期构造函数调 load_injector_hook_entry() → 同 Windows 后半段
   （injector_stub.cpp 的 BootstrapOnce）
3 真身 constructor 里 phase 0：只做 GOT 重写（mimalloc）+ 装 chdir 钩子
                                                    DontStarveInjector.cpp:562-569
4 游戏 chdir("../data") → Inject()                   DontStarveInjector.cpp:501-510
```

> macOS 没有 `dlopen` 重扫钩子（dyld 自己会上报镜像），Windows 没有 `LD_PRELOAD`，三条路殊途同归于"在 `chdir/SetCurrentDirectoryW("../data")` 触发 `Inject()`"。

## Inject() 的九步（层间接线的核心）

`DontStarveInjector.cpp:276-471`，顺序不能换：

```
1 function_relocation::init_ctx()                签名/重定位上下文（capstone），refcount
2 日志：DontStarveInjector_{client|server}.log    spdlog；被 DS_LUAJIT/config.log_level 覆盖级别
3 alloc shim 统计 + rescan_modules               mimalloc 是否接管成功（只在非 Win 有 rescan）
4 ds::sdk::steam::Initialize(isClient)           读已初始化的 SteamUser，或装 UGC016 工坊钩子
5 建 <save>/unsafedata 目录                       mod 与注入器的共享状态通道
6 check_crash()                                   上次崩溃标记 → 直接跳过注入（防连环崩）
7 签名目标上下文 + register_injector_provider()    RuntimeTarget{platform,is_client}
8 LoadGameModConfig()                             配置级联：modinfo → json → 存档 → 环境/命令行
9 PluginHost：
    RegisterCoreOptionSchema + RegisterBuiltinPlugins（空扩展点）
    register_service("ds_lua_puc51_dump", &Dump)  ← 必须早于插件 init
    DynamicPluginLoader.load_all()  → 载入 plugin_*.dll + 注册 schema/签名 provider
    refresh_cascade_after_plugins()  → 把 VM/业务键合进来再解析一次
    core_vm::ForceRunSignatureAndReplace()  → ★ VM 替换在这里发生
    host.resolve(cfg) + load_phase(EarlyNative) → 其余原生插件早期阶段
```

## 层间契约（复刻时必须保持的四条）

1. **L2→L3 只有 `HookStartupEntry` 一个符号**；壳不认识插件、不认识签名，坏了好修。
2. **L3 不静态链接 VM 模块**：`core.vm` 是 `LoadLibrary` 进来的可选模块（`CoreVmBootstrap.cpp:129`）。缺它 = 没有 JIT，但注入与其它插件照常。
3. **签名是数据，不是代码**：`Mod/signatures_{client,server}.json` + `plugin_signatures_*.json`；`SignatureUpdater::create_or_update` 按 **模块基址 + 偏移** 生成/更新，`FunctionRelocation` 负责把"锚"映射到当前进程地址（带软匹配，失败 fail-closed）。
4. **配置级联在插件之后还要再解析一次**（`refresh_cascade_after_plugins`）——VM 相关键由 `core.vm` 注册 schema，只有载入后才能解析出最终值，否则 `LuaVmType` 永远是默认。
