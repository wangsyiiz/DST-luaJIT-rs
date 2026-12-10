# 07 · 技术栈与 crate 选型

## 为什么是 Rust（而不是继续 C++）

| 需求 | Rust 的答案 |
|---|---|
| 注入到别人的 C++ 进程里跑，不能崩 | 无 GC、无运行时、`cdylib` 直接导出 C ABI |
| 大量指针/内存补丁 | `unsafe` 局部化；其余逻辑有借用检查兜着 |
| 与 Lua C API 交互 | `extern "C"` + 函数指针，不依赖任何绑定生成器 |
| 失败要能归因、要能 fail-safe | `Result` + `thiserror`，`inject()` 里统一降级到 PUC |
| 跨平台以后要加 | `#[cfg(target_os)]`，当前只编 Linux |

**不选**：C++（要重写一遍上游 5 万行、且没有内存安全）；Go（有运行时与 GC，注入不合适）。

## crate 清单（都是为"解析二进制 + 打补丁 + 记账"服务的）

| crate | 用在哪 | 为什么选它 | 替代方案 / 备注 |
|---|---|---|---|
| `libc` | `mmap`/`mprotect`/`dlopen`/`dlsym` | 零依赖、直接对系统调用 | `nix` 更安全但更重；注入器要精确控制，选 libc |
| `libloading` | 宿主加载 LuaJIT `.so`、读符号 | 比裸 `dlopen` 安全一点，带 RAII | shim 里故意用裸 `libc::dlopen`（要最小、可控） |
| `goblin` | 解析目标 ELF：导出表、`.eh_frame`(FDE)、build-id | 纯 Rust、无 C 依赖、同时支持 ELF/PE/Mach-O（以后加平台） | `object` 也行；goblin 的 API 更贴底层 |
| `iced-x86` | 反汇编取指令长度（detour 边界安全）、函数指纹 | 纯 Rust、XED 级准确度、支持长度解码器快速路径 | `capstone`（C 依赖，上游用这个；我们不引 C） |
| `serde` + `serde_json` | 签名库读写（与上游 JSON 同构） | 事实标准；`serde_json` 的 pretty 输出便于 diff | 不用 toml：签名库要和上游对齐 |
| `clap` | `dstjit` CLI（sign/verify/exports） | derive 宏，子命令清晰 | 不用 structopt（已合并进 clap 4） |
| `log` + `env_logger` | 宿主与 CLI 日志 | 轻量、可用 `RUST_LOG` 风格控制 | 不引 `tracing`：没有异步、没有 spans 需求 |
| `thiserror` / `anyhow` | 库错误 / CLI 错误 | 库给类型、CLI 图省事 | — |
| `memmap2` | 只读映射目标二进制做扫描 | 避免把 7MB+ 文件读进堆 | 也可 `std::fs::read`，但 mmap 更适合大文件 |
| `once_cell` / `parking_lot` | 全局状态与锁 | `OnceLock` 已能覆盖大部分；`parking_lot` 用于 relay 池与钩子表 | 后续可退化为 `std::sync` |
| `rand` | （未加）测试用随机地址 | 需要时再加 | — |

**明确不引入**：`tokio`（没有异步）、`regex`（对二进制模式太慢，且 `Pattern` 自写更好控制通配）、`bindgen`（不想因为 Lua 头变化而被迫重新生成绑定）、`retour`/`detour-rs`（都试过：前者偏 Windows 语义、后者停更；我们自己的 5B + relay 只有 200 行，可控性更高）。

## 产物形态

```
target/.../libdstjit_host.so   cdylib —— 注入器真身，唯一导出 HookStartupEntry
target/.../libdstjit_shim.so   cdylib —— LD_PRELOAD 壳（可命名成 libInjector.so）：
                                .init_array 里 dlopen 真身并调 HookStartupEntry
target/.../dstjit              bin    —— 离线工具（签名生成/校验/导出列举）
```

- 不做 `staticlib`：我们永远是被 `dlopen` 进别人的进程，静态链进去没有意义。
- 真身与壳**分开两个 .so**：壳要小（`LD_PRELOAD` 时最先加载）、要能在真身缺失时报错退出；真身可以随便大。

## 关键工程约定

| 约定 | 原因 |
|---|---|
| 所有 FFI 入口 `catch_unwind` | panic 跨 `extern "C"` 是 UB；专服还可能被 panic 拖死 |
| 失败一律 `Result`，`inject()` 统一降级 | 专服无人值守：签名失效宁可跑 PUC，也不能起不来 |
| 不链接 LuaJIT 静态库，用 `dlopen` 加载 `libluajit.so` | 避免与游戏自带的 PUC 符号冲突（上游也是这么做的） |
| 签名库与上游 JSON 同构 | 便于对照/迁移；且 `pretty` 输出可逐行 diff |
| 测试只测纯逻辑（模式、签名库、reader 语义、relay 分配） | 需要目标的验证放真机，不在 CI 里跑 |

## 构建与验证（当前状态）

```
cargo test    → 4 个单元测试通过（Pattern 通配、签名库 roundtrip、lua API 过滤、reader EOF 语义）
cargo build   → libdstjit_host.so / libdstjit_shim.so / dstjit 均产出
nm -D         → host 导出 HookStartupEntry；shim 导出 dstjit_shim_bootstrap
```

## 后续可能要加的 crate（现在不加）

| 场景 | crate |
|---|---|
| 需要更严格的指令重定位 | `iced-x86` 已够；必要时加 `zydis` |
| 要解析 `.eh_frame` 的 CI 数据 | `gimli`（比手写 `.eh_frame` 解析省事） |
| 异步不引入；定时器用 `libc::timerfd` | — |
| 内存扫描性能 | `memchr` |
