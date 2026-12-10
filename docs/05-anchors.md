# 05 · 关键锚点（上游 `~/source/DontStarveLuaJIT2`）

> 行号以 2026-12-10 的 `origin/master`（`a102fb9 Mimalloc (#58)`）为准。

## 壳 / 注入

| 主题 | 文件 | 行 |
|---|---|---|
| AheadLib 导出表 | `src/DontStarveInjector/loader/winmm.cpp` | 10-… |
| `Load()` 载真 winmm | 同上 | 393-409 |
| 逐个导出 inline-hook | 同上 | 414-455 |
| `DllMain` / `DS_LUAJIT_SHELL_MODE` | 同上 | 458-497 |
| 启动壳入口 | `src/DontStarveInjector/loader/winmm_main.cpp` | 29 |
| POSIX stub | `src/DontStarveInjector/loader/injector_stub.cpp` | 全文件 |
| 真身定位 / marker | `src/DontStarveInjector/loader/bootstrap/InjectorBootstrap.cpp` | 521 / 455 / 418 / 314 / 349 |
| 真身加载（LoadLibraryEx 标志） | 同上 | 634-650 |
| deps 搜索路径 | 同上 | 575 |
| 触发点（Win） | `src/DontStarveInjector/DontStarveInjector.cpp` | 615-620 |
| 触发点（POSIX） | 同上 | 501-510 |
| 注入一次保护 | 同上 | 598-613 |
| `HookStartupEntry` | 同上 | 622（Win）/ 587（POSIX） |
| phase 0（alloc shim + chdir） | 同上 | 562-569 |
| **`Inject()` 九步** | 同上 | 276-471 |
| `check_crash` 调用点 | 同上 | 353 |

## VM 替换

| 主题 | 文件 | 行 |
|---|---|---|
| `ForceRunSignatureAndReplace` | `src/DontStarveInjector/core/CoreVmBootstrap.cpp` | 178 |
| 确保 core.vm 模块 | 同上 | 129 |
| 导出名 `ds_core_vm_run_signature_and_replace` | 同上 | 44 |
| 服务端软跳过 | 同上 | 181-197 |
| 缺模块 hard fail | 同上 | 206-214 |
| `run_signature_and_replace` | `src/DontStarveInjector/plugins/plugin_core_vm/plugin_core_vm.cpp` | 147 |
| lua_module 锚点解析 | 同上 | 180 |
| 签名生成/更新 | 同上 | 189 |
| `ReplaceLuaModule` 调用 | 同上 | 197 |
| `ReplaceLuaModule` 定义 | `…/plugin_core_vm/game/ReplaceLuaModule.cpp` | 15 |
| **API 逐个 FastHook / anchor** | `…/plugin_core_vm/game/GameLuaContextGame.cpp` | 380-437 |
| `set_native_new_state` | 同上 | 434 |
| `ResetApis` 回滚 | 同上 | 419-455 |
| `CreateLuaStateForCurrentVm` | `…/plugin_core_vm/game/VmSwitch.cpp` | 241 |
| `DS_LUAJIT_set_vm_type` | 同上 | 319 |
| Lua→原生调用桥（GiType/argc） | `…/plugin_core_vm/injector/GameInjectorApply.cpp` | 55-124 |
| Lua 侧注入 API（`luaopen_GameInjector`） | `…/plugin_core_vm/injector/GameLuaModule.cpp` | 全文件（1311 行） |

## 文档 / 数据

| 主题 | 文件 |
|---|---|
| 插件系统指南（L0/阶段/清单） | `docs/plugin-system.md` §1/§2/§6 |
| 函数重定位软匹配 | `docs/function-relocation-match-v2.md` |
| FastHook 接口 | `docs/fast-hook.md` |
| 受保护 mod 的 PUC 语义复刻 | `docs/dst-protected-mod-luajit-masking.md` |
| 网络同步分析（macOS 符号引导） | `docs/network-sync-analysis.md` |
| 延迟补偿 | `docs/lag-compensation.md` |
| 渲染批处理 | `docs/anim-draw-batching-design.md` |
| 签名库 | `Mod/signatures_client.json`、`signatures_server.json`、`plugin_signatures_*.json` |
| 装壳脚本 | `Mod/install.bat`（Win）、`Mod/install_linux.sh`（Linux） |
| 技术栈/项目结构 | `AGENTS.md:5-51` |
| 功能路线（计划表） | `README.md:21-73` |
