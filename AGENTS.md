# AGENTS.md — DST-luaJIT-rs 项目规则

本文件对本仓库所有 agent（含 worker）生效。与个人 bot 的 SOUL/MEMORY 冲突时，以 owner 的明确指令为准，其次是本文件。

## 1. 能力复用铁律（最高优先级）

- 控制台（`dstjit serve`）里**只有两项 web 独占能力**允许不经过 CLI：**存档管理**、**cron 定时任务**。
- **其余凡是 `dstjit` CLI 已有的能力，一律复用 CLI 的同一份实现**，禁止在 `serve/` 里另写一份。包括但不限于：起服/停服（进程启动、cwd、`-conf_dir`、控制台 FIFO）、日志、控制台命令与回执等待、模组安装/列表/启用、安装/卸载、状态、签名校验、诊断、`dstjit.json` 的键名与默认值解析。
- **同一能力只允许一处实现**：`Command::new(<专服二进制>)` 只允许在 `run::spawn_shard` 内部；`libc::kill(` 只允许在 `run.rs`；"写命令 + 轮询日志等回执"只允许在 `cmd.rs`；`dstjit.json` 键名只允许出现在 host/cli 的唯一实现处。
- 违反即缺陷，由 `tools/check-single-impl.sh`（接在 `tools/test-all.sh` 里）机械判定。

## 2. 验收

- 碰进程启动、FIFO、控制台通道的改动，**必须有真机证据**：日志出现 `World generated`、`GET /api/players` 返回 200、`POST /api/server/stop` 干净退出。假可执行文件的单测绿了不算通过。
- 每个模块的验收线按其职责定；签名失效直接报 Error。

## 3. 产品与技术口径

- 我们是 **Linux 端**：二进制称「可执行文件 / 二进制 / ELF」，文档、派工单、CLI 帮助里不得出现 exe / PE / Winmm。
- LuaJIT 采用 **vendor 官方 v2.1 + `patches/` 编号补丁**（P3 拒绝预编译字节码、P1a `string.dump` 走宿主 PUC 桥、P4 upvalue 上限、P6a `load(reader)` 首调 EOF 重试），vendor 目录保持纯净。
- 上游只作**方法与行为参考**：不引入其代码、不提交其源码副本；实现前先看上游怎么做，并在派工单里引用调研笔记。
- 所有包长度由组件层传入、编码时动态计算，禁止写死字节常量。

## 4. 交付纪律

- 推送只走 SSH，不得改 HTTPS；SSH 连续失败超过 3 次即停下报告 owner。
- worker 不得自行合并；合并只由技术经理执行，且必须 owner 明确同意。
- 合并后立刻清掉对应工作区的 `target/`（源码、分支不动）。
- 视觉判定权归 owner：agent 只按明确数值实现并回报读数（对比度、尺寸、透明度、DOM 高度），不得自行"看起来更好"地调参。
- 未获授权不得新增说明性文案（Dialog 描述、空态说明、字段 help、副标题）；错误码到人话的映射、aria-label/title 属功能必需，可保留。

## 5. 安全边界（只针对用户输入）

- **只有用户直接输入的数据需要校验**：数量/数值范围、名称与脚本长度、URL 路径段（必须防目录穿越）、任务类型等。这些在 API 入口做白名单/范围检查并返回 400。
- **内部生成的数据不校验**：例如 `userid`（来自我们自己解析的 `/api/players`）、`prefab`（来自 `/api/items` 目录与 UI 选择）、`shard` 名（来自 cluster 解析）、`cluster` 名（来自我们自己的存档扫描）。它们由本项目产出，可信；不要再为它们写前缀白名单或正则——枚举前缀只会把真实数据挡在外面（KU_ / OU_ 的教训）。
- 拼接 Lua 或命令行时仍要做**运维性转义**（`"`、`\` 等），这不是"怀疑数据"，是保证拼接结果不被偶发字符打断。
- `/api/console/cmd` 的 `text` 是管理员直接输入的 Lua，按原样发送，只做长度上限。

## 6. 「dstjit cmd」的边界（补充第 1 条）

- `dstjit cmd` 的职责就是**把一行文本（Lua）写进控制台 FIFO**，并可选等待回执。凡是"往专服控制台送一行 Lua"的需求，只要经 `cmd::send_line`（发送）与 `cmd::wait_marker`（回执）这同一份实现，就视为已复用 dstjit 能力，**不需要为此新增 CLI 子命令**。
- 具体例子：控制台的 `GET /api/players`、`POST /api/players/give`、`POST /api/players/kick`、cron 定时任务执行脚本，都是"拼 Lua 串 → `cmd::send_line` → 需要回执时 `cmd::wait_marker`"。
- 只有需要新的**本地副作用**（改文件、起停进程、装模组等）才要求复用对应 CLI 能力的同一份实现。
