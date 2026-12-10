# 03 · 侵入进程全过程（重点）

> 结论均带 `文件:行`。流程按时间顺序排列，每一步写"为什么在这一步做"。

## 0. 前提：为什么"换 DLL"能进进程

Windows 的 DLL 搜索顺序**优先应用目录**：游戏 exe 在 `bin64/`，它导入 `winmm.dll` 时先找 `bin64\winmm.dll`。把该文件换成我们的代理壳，壳就能在游戏 `main` 之前拿到执行权，再用 `LoadLibrary` 拉系统 `winmm.dll` 把真实功能转回去。
锚点：`Mod/install.bat:6` 注释"put the injection shell (Winmm.dll) into the game bin64"、`:59-71` 拷贝。

Linux 没有这种"本地目录优先"的等价机制，改用 `LD_PRELOAD=./lib64/libInjector.so` 的启动脚本（`Mod/install_linux.sh:228/244`），该 `.so` 只是 stub。

## 1. 壳（shell）—— 只做两件事

### 1.1 Windows：AheadLib 代理（`loader/winmm.cpp`，498 行）

```
导出面：`#pragma comment(linker, "/EXPORT:xxx=AheadLib_xxx,@n")` 覆盖 winmm 全量 API（1-80+ 个）
    loader/winmm.cpp:10-...
Load()：GetSystemDirectory + "\\winmm.dll" → LoadLibrary 存 g_OldModule     :393-409
GumFoundCb：枚举壳自身导出，逐个 Hook(壳里的 fake 地址 → 真 winmm 同名地址)   :414-455
    · 跳过 AheadLib_* 与 C++ mangle（'?'）—— 内部符号不能当 winmm API
    · 找不到真函数就 MessageBox + exit(1)（宁可死，不做半吊子）
DllMain(PROCESS_ATTACH)                                                      :458-497
    Load() 成功后：
      DS_LUAJIT_SHELL_MODE 诊断开关（0=全开 1=只装系统 winmm 2=只装钩子 3=只装注入器）
      module_enumerate_exports → 上面那圈 hook
      DontStarveInjectorStart()                                              winmm_main.cpp:34
```

`DontStarveInjectorStart()` 里：`wait_debugger()`（文件名含 `dontstarve` 且存在 `Debug.config` 时 `AllocConsole`；`DS_LUAJIT_WAIT_DEBUGGER=1` 才死等调试器）→ `load_injector_hook_entry()` → 调用它。

### 1.2 Linux：stub（`loader/injector_stub.cpp`，36 行）

静态初始化器 `BootstrapOnce`：`load_injector_hook_entry()` → `fn()` → 写 boot log。**没有**导出 hook 那一套（Linux 不需要代理 winmm）。

## 2. 真身定位与加载（`loader/bootstrap/InjectorBootstrap.cpp`，725 行）

```
resolve_injector_module()                                          :521
 ├ 读 marker：<游戏根>/data/unsafedata/ds_luajit_injector.path     :455 (:418 写)
 │    —— install 脚本会把本次安装的模块绝对路径覆写进去（README:93）
 ├ 失败则 scan_mod_injector()：mods/* 与 workshop/content/322330/* 下按
 │    looks_like_mod_root / find_module_in_dir 找                    :314/:247
 └ 命中后 pin_success() 记来源（日志用）                            :349
LoadLibraryExW(path, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR
              | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_USER_DIRS)   :634-643
   · 失败回落 LoadLibraryW；再失败写 boot log（含 GetLastError）
   · 加载前 configure_injector_deps_search(mod_root, …)：把包的 deps/ 加进 DLL 搜索路径  :575
GetProcAddress(h, "HookStartupEntry")                              :650
⇒ 壳到这一步结束；后续全部在真身里
```

**端口含义**：真身可以不在 `bin64`，可以在工坊目录（`3444078585`）——壳靠 marker/扫描找到它。这就是为什么"装壳"与"装本体"是两个独立动作。

## 3. 触发点：`../data`（整个方案最关键的一个赌注）

```cpp
// Windows  DontStarveInjector.cpp:615-620
static BOOL WINAPI SetCurrentDirectoryW_hook(LPCWSTR path) {
    if (path && std::wstring_view{path} == L"../data") inject_from_startup_entry();
    return original_SetCurrentDirectoryW(path);
}
// POSIX    DontStarveInjector.cpp:501-510
int chdir_hook(const char *path) {
    if ("../data"sv == path && !injector) { Inject(isClientMode); … }
    return origin(path);
}
```

`inject_from_startup_entry()`（`:598`）用 `atomic_bool` 保证只注入一次，`is_client_mode` 靠 exe 名是否含 `dontstarve_dedicated_server_nullrenderer` 判定。

**为什么要卡这里**：更早（`DllMain`）游戏主模块还没初始化、Steam 还没起来、配置还读不到；更晚 Lua 脚本已经 `load`，替换 API 会撞已经在跑的 state。`../data` 是引擎自己写死的启动路径，稳定且早于脚本。

## 4. `Inject()` 九步（`DontStarveInjector.cpp:276-471`）

| # | 动作 | 行 | 失败后果 |
|---|---|---|---|
| 1 | `function_relocation::init_ctx()` | 282 | `showError("can't init signature")` 直接返回 |
| 2 | 建日志（client/server 分文件，**追加不截断**） | 291-301 | — |
| 3 | alloc shim 状态/统计 + 非 Win 的 `rescan_modules` | 333-338 | 只是覆盖度 |
| 4 | `ds::sdk::steam::Initialize(isClient)` | 341 | 工坊目录可能拿不到 |
| 5 | 建 `<save>/unsafedata` | 347-351 | mod 相对写会失败 |
| 6 | `check_crash()` | 353 | **直接跳过注入**（防连环崩） |
| 7 | `sig::RuntimeTarget{platform,is_client}` + `register_injector_provider` | 361-372 | 签名 provider 缺失 → 后续解析失败 |
| 8 | `LoadGameModConfig()` | 373 | 配置级联失败 |
| 9 | PluginHost：schema → `register_service(ds_lua_puc51_dump)` → `DynamicPluginLoader.load_all` → `refresh_cascade_after_plugins` → **`core_vm::ForceRunSignatureAndReplace`** → `resolve` + `load_phase(EarlyNative)` | 379-462 | 见下 |

第 9 步里两个细节值得抄：

- `ds_lua_puc51_dump` 服务必须在任何插件 init 之前发布，否则 `core.vm` 找不到它会让 `string.dump` 静默退回 LuaJIT 字节码（注释 `:386-392` 明说这是 hard failure 而非 fallback）。
- `ForceRunSignatureAndReplace` 之后才 `load_phase(EarlyNative)`：VM 必须先就位，其它原生插件才敢装钩子。

## 5. VM 替换全链路（`core.vm`）

### 5.1 定位 Lua 模块

```
CoreVmBootstrap::ForceRunSignatureAndReplace()                    core/CoreVmBootstrap.cpp:178
 ├ 服务端可被 DS_LUAJIT_FORCE_DISABLE_VM=1 或 DisableJITWhenServer 软跳过      :181-197
 ├ EnsureCoreVmModuleLoaded()：按 plugin 搜索目录 LoadLibrary plugin_core_vm    :129
 │    （工坊里可能是 .dll.pkg，PackagedModule 负责物化）                        :57
 └ GetProcAddress("ds_core_vm_run_signature_and_replace")                       :44
```

### 5.2 签名 → 地址

```
run_signature_and_replace()                                       plugin_core_vm.cpp:147
 ├ loadlib(lua51_name)                     // 只为拿"PUC 5.1 参考实现"做探针
 ├ ds::sig::host_resolve("core.vm.lua_module", &report)             :180  → lua_module 基址
 ├ set_lua_module_base(base)                                        :188
 ├ SignatureUpdater::create_or_update(is_client, lua_base)          :189
 │    → Signatures{ funcs[name].offset } + ListExports_t
 └ ReplaceLuaModule(mainPath, signatures, exports)                  :197
```

签名数据落盘在 `Mod/signatures_{client,server}.json` 与 `plugin_signatures_*.json`；偏移是**相对模块基址**，`ReplaceLuaModule` 里用 `lua_module_base() + offset` 还原（`game/ReplaceLuaModule.cpp:20-21`）。

### 5.3 改写游戏自己的 Lua API（`game/GameLuaContextGame.cpp:380-437`）

```cpp
for (auto &[name, address] : exports) {
    auto **api = name2apis.at(name);            // 游戏 lua 模块里该 API 的"函数指针槽"
    const bool isVmAnchor = (name == "lua_newstate");
    auto rc = ds::FastHook::Install(interceptor, *api, newaddr, (void**)&original);
    //  ALREADY_REPLACED 且是 anchor：保留上一个 VM 装的钩子，只刷新槽里的 trampoline
    //  ALREADY_REPLACED 非 anchor：先 Revert 再重装（否则叠在已打补丁的 prologue 上）
    *api = original;                            // 槽里存 trampoline，供"直调原生"用
    if (isVmAnchor) { set_native_new_state((LuaNewStateFn)original); }
}
```

要点：

- 替换的是**函数体入口**（FastHook = 5 字节 `E9` 直跳 + 中继页），不是导出表/IAT——所以游戏内部任何直调也会落到注入器；
- `lua_newstate` 是 **VM anchor**，跨 VM 切换**不拆**（拆了会露出"引擎直调原生入口"的窗口），它的 trampoline 被缓存成 `native_new_state`；
- 其余 API 在切换 VM 时先 `Revert` 再重装（`ResetApis` 见 `:419-455`），保证不会叠两层补丁。

### 5.4 建 state 时决定用哪个 VM

```cpp
// VmSwitch.cpp:241
lua_State *CreateLuaStateForCurrentVm(lua_Alloc f, void *ud, entryName) {
    // jit  → ctx.api._luaL_newstate()   （LuaJIT 的 luaL_newstate）
    // puc  → native_new_state(f, ud)    （游戏原来的 PUC 5.1，经 trampoline）
}
```

`ReplaceLuaModule` 末尾 `RequestVmType(get_lua_vm_type(cfg))` + `ReinitializeCurrentVm("ReplaceLuaModule startup")`（`game/ReplaceLuaModule.cpp:33-34`）——即"配置里的 `LuaVmType` 决定本次给 LuaJIT 还是 PUC"。运行期还能 `DS_LUAJIT_set_vm_type` 切换（`VmSwitch.cpp:319`）。

### 5.5 PUC 5.1 字节码桥

`string.dump` 在 LuaJIT 下仍返回 **真 PUC 5.1 字节码**：L0 发布 `ds_lua_puc51_dump` 服务，VM 侧（`lj_ds_puc_dump` 槽）调用它。缺服务 = mod 的 `string.dump` 静默变 LuaJIT 字节码（上游把这条当 hard failure 处理）。

## 6. 失败路径（复刻时必须一模一样地设计）

| 场景 | 上游行为 | 出处 |
|---|---|---|
| 壳找不到真身 | 写 boot log，不注入，游戏照常跑 | `InjectorBootstrap.cpp:616-680` |
| 壳里某个 winmm 导出对不上 | `MessageBox` + `exit(1)` | `winmm.cpp:430-437` |
| 上次崩溃过 | `check_crash()` 失败 → 跳过注入 | `DontStarveInjector.cpp:353` |
| `plugin_core_vm` 缺失 | `hard_fail`：stderr + MessageBox + `exit(1)`（CI 可用 `DS_LUAJIT_FORCE_NO_CORE_VM=1` 绕过） | `CoreVmBootstrap.cpp:206-214` |
| 签名解析不到 lua_module | 返回 false，**注入继续**（没有 JIT） | `plugin_core_vm.cpp:180-183` |
| 某 API 钩装不上 | `ResetApis` 全量回滚已装的钩子 | `GameLuaContextGame.cpp:419-455` |
| 服务端 | `DisableJITWhenServer` / `DS_LUAJIT_FORCE_DISABLE_VM=1` 软跳过 VM | `CoreVmBootstrap.cpp:181-197` |

## 7. 完整时间线（一屏版）

```
进程创建
 └ bin64\Winmm.dll 被加载（本地目录优先）
    └ DllMain: Load 真 winmm → 逐个导出 inline-hook 回真函数
       └ DontStarveInjectorStart → 定位真身(marker/scan) → LoadLibrary → HookStartupEntry
          └ 装 SetCurrentDirectoryW 钩子
游戏初始化
 └ SetCurrentDirectoryW(L"../data")
    └ Inject(isClient)
       ├ 签名上下文 / 日志 / alloc shim / Steam / unsafedata / 崩溃检查
       ├ LoadGameModConfig（级联）
       ├ PluginHost: schema → 服务(ds_lua_puc51_dump) → 载入 plugin_*.dll
       ├ refresh_cascade_after_plugins
       ├ core.vm: 解析 lua_module → SignatureUpdater → ReplaceLuaModule
       │    └ 对每个 Lua API 装 FastHook（lua_newstate = anchor）
       ├ 其余插件 EarlyNative
       └ DisableScriptZip（让 mod 脚本按文件读，配合 IO 劫持）
游戏建 Lua state
 └ CreateLuaStateForCurrentVm → LuaJIT（默认）或 PUC（配置/服务端禁用）
```


---

## 8. Linux 专章（我们的唯一目标平台）

> 上面 §1-§7 是两条平台共用主干；本节只列 Linux 与 Windows 的差异，其余原样照抄。

### 8.1 壳 → stub（没有 winmm，也不需要代理）

```
装：install_linux.sh:66  stub 装到 <game>/bin64/lib64/libInjector.so
    :190-197            从包内 lib64/libInjector.so 拷贝
启动：:228 / :244        export LD_PRELOAD=./lib64/libInjector.so  （写进启动脚本 launcher）
代码：loader/injector_stub.cpp（36 行）—— 只有静态初始化器：
      load_injector_hook_entry() → fn() → 写 boot log
```

与 Windows 的区别：Windows 的壳必须"导出全量 winmm 并逐个 hook 回真函数"才能骗过导入表；Linux 走 `LD_PRELOAD`，**不需要导出任何东西**，只负责把真身 `dlopen` 进来。

### 8.2 触发点：`chdir("../data")`

```
DontStarveInjector.cpp:520-560  install_posix_startup_hook()
  · dlsym(RTLD_DEFAULT, "chdir") → ds::gum::replace(..., chdir_hook, &origin)
  · 非 macOS 再挂 dlopen/dlmopen 的重扫钩子（新镜像要加入 alloc shim）
DontStarveInjector.cpp:501-510  chdir_hook：path == "../data" 且未注入过 → Inject(isClientMode)
判定客户端：exe 路径不含 dontstarve_dedicated_server_nullrenderer
```

### 8.3 其它与 Windows 不同、但对我们有影响的点

| 项 | Windows | Linux |
|---|---|---|
| alloc shim | 对 `msvcr90/ucrtbase` 导出入口打 5B detour | 改**非系统模块**的 `ELF GOT`（`R_X86_64_JUMP_SLOT`/`GLOB_DAT`，逐页恢复 `PT_GNU_RELRO` 权限，`-fcf-protection=branch` 对齐 `.plt.sec` IBT）（CHANGELOG「全局分配切换到 mimalloc」） |
| VM 共享库 | `lua51.dll` / `luajit.dll` | `liblua51.so` / `libluajit.so`（`DefaultLua51LibraryName()` / `DefaultLuajitLibraryName()`） |
| 符号解析 | PE 导出表（`GetProcAddress`） | ELF 动态符号表；模块按 stem 枚举（`loaded_module_path_by_stem`，`CoreVmBootstrap.cpp:97`） |
| 签名锚 | 函数 prologue 字节 | 也大量用 **FDE（.eh_frame）入口**作锚（`plugin_debug_profiler/ProfilerSignatures.cpp:60/78/95` 标注 "linux-x64, FDE entry"）⇒ 我们自产的签名库要把 `.eh_frame` 解析进指纹 |
| 日志 | `msvc_sink` + 文件 | 仅文件（`DontStarveInjector_server_master.log` 等，`DontStarveInjector.cpp:298-301`） |
| 卸载清理 | `install.bat:140` 删 `bin64\winmm.dll` | `install_linux.sh:169` 删 `lib64/libInjector.so`，并从 launcher 摘掉 `LD_PRELOAD` |

### 8.4 对 Rust 实现的直接结论

```
① 壳可以用 Rust 写（不需要 C）：一个 cdylib，静态初始化器里 dlopen 真身 + 调 HookStartupEntry
   —— 因为 Linux 不需要导出代理，Windows 那条"薄 C 壳"的理由在这里消失。
② 注入器本体建议单 .so：不做插件系统后，PluginHost/DynamicPluginLoader 整套可以删，
   core.vm 直接编进去，`plugin_core_vm.so` 这个可选模块边界可以不保留。
③ 必须移植的两块平台特性：ELF GOT 改写（mimalloc）、FDE 签名锚解析。
④ 启动脚本必须由我们生成（LD_PRELOAD 写错就完全不注入，且没有任何报错窗口可看）。
```


### 8.5 只看专服（所有者已定：不做客户端）

```
目标进程：dontstarve_dedicated_server_nullrenderer_x64
         · 一个存档 = 两个进程（master + caves），各自独立注入
         · isClient 恒为 false（上游靠 exe 名判：DontStarveInjector.cpp:607-608）
         · Steam 侧不读账号，工坊目录来自 -ugc_directory 或 UGC016 回调
启动方式（上游 install_linux.sh:222-236 的做法，照抄即可）：
  mv dontstarve_dedicated_server_nullrenderer_x64 → ..._x64_1
  写 wrapper：#!/bin/bash
             export LD_LIBRARY_PATH=./lib64
             export LD_PRELOAD=./lib64/libInjector.so
             ./dontstarve_dedicated_server_nullrenderer_x64_1 "$@"
  ⇒ 客户端那条（dontstarve_steam_x64）我们不碰
```

专服特有的四点影响：

| 点 | 影响 |
|---|---|
| **无人值守** | 崩溃代价 = 整服掉线 ⇒ 崩溃护栏（`check_crash`/sentinel）比客户端重要得多；首次失败就应自动回 PUC |
| **Klei 更新会改偏移** | 签名失效必须 **fail-safe**：解析失败 → 本次按 `game` 跑（不注入 VM），绝不能让服起不来 |
| **mod 语义更重** | 服务端 mod 决定世界逻辑（prefab/组件/世界生成）；VM 差异（`pairs` 顺序、GC 时机、协程、`string.dump`）在这里直接变成"世界跑不起来" |
| **性能口径只有 tick** | 没有渲染线程；收益体现在 tick p50/p99、世界生成墙钟、GC 停顿 |
