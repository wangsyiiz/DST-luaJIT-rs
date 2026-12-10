# DST-luaJIT-rs

**定位（已定，不再讨论）**：给 DST **专服**（Linux）—— **让服务端跑得更快、且服务器端的 mod 还能用**。

**手段**：用 Rust 复刻 `DontStarveLuaJIT2` 的主干 —— 注入 DST 客户端/专服进程，API 级完全接管 Lua 运行时（默认 LuaJIT，保留 PUC 启动开关），并复刻语言层兼容语义。**不做**完整 Rust 服务端，不做业务插件。

本目录只放分析与设计，不放实现代码。实现仓另开。

## 范围决策（2026-12-10，所有者定）

```
平台：**只做 Linux x64 专服**（`dontstarve_dedicated_server_nullrenderer_x64`，含 master/caves）。
      **不做客户端**；Windows/macOS 的上游实现只作参考。
范围：**VM 替换 + 兼容层**（字节码桥、reader 语义、能力授权、IO 劫持、alloc shim、崩溃护栏、配置、签名）。
插件：**留接口、暂不实现**——见 [06-plugin-interface.md](docs/06-plugin-interface.md)；
      渲染/网络/存档等 14 个业务插件不做。
VM：  **API 级完全接管**（每个 lua_State 都由我们的 VM 创建）；保留 PUC 开关，
      **不做热切换**（启动时二选一 jit / game）。
```

## 现状（2026-12-10）

- 上游参考实现：`~/source/DontStarveLuaJIT2`（`fesily/DontStarveLuaJIT2`，Apache-2.0，`modinfo` 3.5.4，`src/` ≈ 5.3 万行 C/C++）。
- 本目录文档：把上游**架构 → 模块层级 → 每层功能 → 层间接线**读通，重点落到**侵入进程的完整链路**，并给出 Rust 复刻的分层映射与取舍。
- 结论一律带 `文件:行` 锚点，见 [05-anchors.md](05-anchors.md)。

## 文档索引

| 文件 | 内容 |
|---|---|
| [00-positioning.md](00-positioning.md) | 定位、两条承诺的可测验收、边界 |
| [01-architecture.md](01-architecture.md) | 五层架构、Windows/Linux 两条启动时序、层间契约 |
| [02-modules.md](02-modules.md) | 模块清单、依赖图、每模块职责与对外接口 |
| [03-injection.md](03-injection.md) | **侵入进程全过程**（shell → 真身 → 触发点 → Inject 九步 → VM 替换） |
| [04-rust-port.md](04-rust-port.md) | Rust 复刻蓝图：分层映射、可 Rust 化 / 必须 C 的边界、风险清单 |
| [05-anchors.md](05-anchors.md) | 关键文件:行 锚点表（便于回查上游） |
| [06-plugin-interface.md](06-plugin-interface.md) | 插件接口骨架（现在留什么、以后补什么、验收） |
| [12-cli-and-image.md](12-cli-and-image.md) | CLI 子命令面与 Docker 镜像交付契约（安装/更新/签名/自检） |

## 三句话摘要

1. **注入靠"换 DLL"**：Windows 把游戏 `bin64/Winmm.dll` 换成 AheadLib 代理壳（导出全量 winmm API 并逐个 inline-hook 回系统 winmm），壳的 `DllMain` 再 `LoadLibrary` 真 Injector；Linux 用 `LD_PRELOAD=./lib64/libInjector.so` 的 stub。
2. **注入时机靠 hook 一个确定性早期调用**：Windows hook `SetCurrentDirectoryW("../data")`，Linux hook `chdir("../data")` —— 游戏启动必然带着 `"../data"` 切目录，此刻 Lua 脚本还没加载。
3. **VM 替换不是"换库"，是"换函数体"**：用签名解析出游戏自带 Lua 5.1 每个 API 的真实地址，用 FastHook 就地改写函数体跳到注入器的分派函数；`lua_newstate` 是 **VM anchor**（只装一次、跨 VM 切换保留，trampoline 缓存为 `native_new_state`），由它决定本次返回 PUC 5.1 state 还是 LuaJIT state（`CreateLuaStateForCurrentVm`）。

## 与上游的边界

- 上游是**客户端/专服进程内侵入**，本项目方向已经被所有者定为同一路线（不再是"完整 Rust 服务端"）；上游代码 Apache-2.0，可参考其结构与签名数据格式，但**签名/地址是游戏版本相关的数据**，必须按我们自己的目标版本重新生成。
- 上游的插件业务（渲染批处理、延迟补偿、存档 fork…）与 VM 替换是**解耦**的：Rust 复刻第一阶段只做 L0 + core.vm 等价物，其余插件留着不接。
