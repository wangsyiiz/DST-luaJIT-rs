# 08 · 接缝契约（形状先定，实现后补）

这一单只定**接缝的形状**：类型、trait、JSON schema 与不变量。所有 stub 返回
`Err(Unsupported("todo: ..."))`，不使用 `unimplemented!()` / `panic!()`。

状态含义：

```
已定   形状/契约已进入本分支，后续实现不得改公开形状
已定*  形状已定，但依赖另一分支或后续任务才能验收
待 #N  未知项归属任务号；#4/#6/#8/#10 见协调方的任务编号
```

## 接缝总表

| 接缝 | 两侧模块 | 已知部分 | 未知部分 | 依据(文件:行/实测) | 状态 |
|---|---|---|---|---|---|
| 签名→钩装 | `sig` → `hook` | 名字 / 偏移 / pattern 形状；`offset = rva - anchor.rva` 的校验规则 | pattern 生成算法细节（待 exports 分支 v2） | `crates/dstjit-sig/src/db.rs:87-106`（schema）；`db.rs:134-176`（校验）；`crates/dstjit-sig/src/pattern.rs:15-32` | 已定*（待 exports 分支 v2） |
| 钩装→VM | `hook` → `vm` | ReplaceApis v1：anchor 只装一次并缓存 `native_new_state`；非 anchor 二次安装先 revert；失败全量回滚（anchor 除外）；`plan_apis` dry-run 20 条地址与 JSON rva 对得上；trampoline/重定位/relay/逐字节复原 | 真机 ReplaceApis 接线仍待后续；运行期 VM 切换不做 | `crates/dstjit-vm/src/replace.rs:35-156`（ReplaceApis/plan）；`crates/dstjit-vm/src/replace.rs:242-355`（回滚/anchor/不叠补丁/20 条 fixture）；`crates/dstjit-vm/src/seams.rs:15-133`；`crates/dstjit-hook/src/tests.rs:180-294`；`docs/03-injection.md:136-137`；`docs/04-rust-port.md:48` | 已知（ReplaceApis v1 + T1–T5 覆盖） |
| host→VM | `host` → `vm` | `chdir("../data")` 触发点（`smoke_exe` 已验证）；Linux `LD_PRELOAD` 启动链（shim→host 已验证）；`CreateStateForCurrentVm` JIT/game 二选一；dlopen `libluajit-p3.so` + 冻结签名库 API 表；JIT `luaL_newstate/luaL_openlibs`，game native trampoline；失败 ERROR 回退 game | 真机注入接线与服务端实测仍待后续；不做运行期热切换 | `crates/dstjit-vm/src/state_create.rs:240-360`（init/state/fallback）；`crates/dstjit-vm/src/state_create.rs:544-784`（JIT/game/回退/同 VM 指纹测试）；`artifacts/libluajit-p3.so`、`artifacts/signatures_server.json`；`crates/dstjit-host/src/inject.rs:27-116`；`crates/dstjit-shim/src/lib.rs:34-94`；`docs/03-injection.md:49-54`、`docs/03-injection.md:209-216` | 已知（#9 JIT/game 二选一 + 回退测试） |
| VM→兼容层 | `vm` → `compat` | `string.dump` 必须出 PUC 5.1 字节码；`load(reader)` 首调 EOF 需再调一次 | `authz` / `io_hijack` 与 VM 的分界（谁 scrub、谁钩 file interface，待 #10） | `crates/dstjit-compat/src/authz.rs:1-15`；`crates/dstjit-compat/src/io_hijack.rs:1-15`；`docs/03-injection.md:153`；`docs/04-rust-port.md:71-74`、`docs/04-rust-port.md:211-212` | 已定*（待 #10） |
| 配置→全体 | `common` | 读取顺序 `DSTJIT_CONFIG` > 可执行同目录 `dstjit.json` > 内置默认；六字段默认值；坏 JSON/缺字段/非法值回退并写 ERROR；生效值回显；`sentinel_dir` 绝对化；`DSTJIT_<role>.log` 分进程日志 | 完整级联（modinfo → 存档 → env/cmd）仍待后续；本单只覆盖三层读取 | `crates/dstjit-host/src/config.rs:64-103`（读取/校验）；`crates/dstjit-host/src/inject.rs:25-116`（配置/护栏/注入）；`crates/dstjit-host/src/crash.rs:16-45`（sentinel）；`crates/dstjit-host/src/logging.rs:16-83`（role/日志）；`crates/dstjit-shim/tests/smoke_e2e.rs:87-217`（a–d/role）；`docs/01-architecture.md:71-86` | 已知（#6 覆盖本层读取顺序） |

> 每条接缝都有状态；"未知部分"均指向后续任务号或明确分支，没有空项。

## 契约落地位置

| 契约 | 位置 | 不变量/验收 |
|---|---|---|
| `Error` 分类（serde） | `crates/dstjit-common/src/error.rs` | `Elf/Fde/Signature{NotFound,Ambiguous,PatternMismatch}/Hook{Patch,Relay,Unsupported}/Config/Io/Unsupported`；序列化往返用例 |
| `Config` 强类型 | `crates/dstjit-common/src/config.rs` | 缺键取默认、非法值 `Err(Config)`、每字段注明"谁在读它" |
| 签名库 schema v2 | `crates/dstjit-sig/src/db.rs` | 只做 load/save/validate；未知版本、缺字段、offset/锚不一致均 Err |
| `LuaApiTable` / `HookInstaller` / `HookHandle` | `crates/dstjit-vm/src/seams.rs` | 每个 trait/类型三条 doc 不变量；空实现返回 `todo` 错误 |
| `Phase` / `PluginDesc` | `crates/dstjit-host/src/seams.rs` | 每个类型/trait 三条 doc 不变量；只留位，不实现插件系统 |

## schema v2 的硬规则

```
① format_version != 2            → Err(Unsupported)
② 缺字段 / 字段类型不对          → Err(Config)      （serde 反序列化失败）
③ symbol.offset != rva - anchor.rva
   anchor_distance != backup_anchor.rva - anchor.rva
                                  → Err(Signature(PatternMismatch))
④ 只实现 load/save/validate；扫描、FDE、指纹、调用图不在本模块
```

## 三条全局不变量（适用于本表所有接缝）

```
① anchor（lua_newstate）只装一次、跨 VM 切换保留；
② 装钩失败必须整体回滚到零钩子；
③ 不做运行期热切换（LuaVmType 只在启动时读一次）。
```
