# 27 · Host 侧每帧（tick）耗时打点

- 日期：2026-12-12（Asia/Shanghai）
- 分支：`jerry/tickprobe`（从 `main` `8f520e1` 拉出）
- 主机：WSL2 Linux 6.6.87.2，`nproc=12`
- 服务器：`/home/jerry/source/dst-server`，DST build `765779`，二进制 sha256
  `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`
- 存档：`Cluster_TickProbe` 的每次运行副本（见 §5.1；`Cluster_Baseline` 未改动）

## 1. 背景与目标

mod 侧探针被沙箱挡住：`GLOBAL.scheduler` 不可见、没有 `rawget`/`pcall`、
`AddClassPostConstruct("scheduler")` 报 class 路径无效。因此改在 host（Rust）
侧做每 tick 打点，要求：

1. 只有 `DSTJIT_TICK_PROBE=1` 才启用，默认关闭、零开销；
2. 拿到引擎的 `lua_State*` 后注入 Lua，包住真实的每 tick 入口；
3. 每 600 tick 往 host 日志写一行统计；
4. `tools/bench-tick.sh` 可重复跑 `puc` / `jit` 两组并输出 p50/p95/p99。

## 2. 实现路线

### 2.1 先拿到 `lua_State*`

host 在启动注入点（`chdir("../data")`）按 VM 模式装一个 `lua_pcall` 入口钩：

- `vm=game`（`puc`）：用 `signatures_server.json` 里的 `lua_pcall` RVA +
  模块基址装钩；
- `vm=jit`：装到 LuaJIT 库真实的 `lua_pcall` 导出上（引擎的 `lua_pcall`
  已经被 API 替换层跳到同一个地址）。

第一次被调用时即可从第 1 参拿到 `lua_State*`。host 只在
`DSTJIT_TICK_PROBE=1` 时解析签名/装钩，默认路径不碰 Lua。

### 2.2 注入 Lua：包住真实的每 tick 入口

在 pcall 返回后尝试注入（每 4 次 pcall 一次，最多 120 s，命中两个不同
Lua 全局环境后停止）。注入 chunk 用 `rawget(_G, "...")` 读取全局，避开
`strict.lua` 的 `__index`。

**实际 API 形状与任务描述不同**：这个 DST build 的 `scheduler` 对象上没有
`Update` 方法。`scripts/scheduler.lua` 暴露的是：

```text
update.lua: Update(dt)
  -> RunScheduler(tick)
       -> scheduler:OnTick(tick)
       -> scheduler:Run()
```

所以探针按以下顺序选择入口：

1. 全局 `RunScheduler`（本次真机命中的路径，`status=3`）；
2. `scheduler.Run` / `scheduler.Update`（`status=6`）；
3. 全局 `Update`（`status=7`，兜底）。

包装体不改变参数/返回值，只做：

```lua
local t0 = dstjit_tick_now()          -- host clock_gettime(CLOCK_MONOTONIC)
local r = orig(...)
dstjit_tick_sample(dstjit_tick_now() - t0)
return r
```

采样和统计都在 host：每次样本是一个 tick 的 scheduler 执行时间，单位
毫秒；每 600 个样本按 nearest-rank 算 p50/p95/p99，写一行
`DSTJIT_TICK n=600 avg=... p50=... p95=... p99=... max=...`。进程正常
退出时（`c_shutdown()`）由 `atexit` 再写一行
`DSTJIT_TICK_TOTAL n=... ...`，bench 用它做整段 600 s 的总体统计。

### 2.3 为什么选这条，而不是纯 host 计 `lua_pcall` 时长

纯 host 方案只需 `clock_gettime` 包住每次 `lua_pcall`，但它无法稳定回答
“这是不是一帧”：

- 引擎一帧内会多次 `lua_pcall`（主循环、脚本内部 `pcall`、任务恢复等），
  “每 N 次调用”不是稳定的帧边界；
- 不同脚本/状态机调用的 pcall 时长混在一起，不能代表 tick；
- 任务本身也允许“两条路选能稳定产出数据的那条，并说明为什么”。

包装 `RunScheduler` 后一个 tick 恰好一个样本，边界由引擎自己的调用点
决定；计时仍用 host 的 `CLOCK_MONOTONIC`，不依赖 Lua 的 `os.clock`
（后者是进程 CPU 时间，不是墙钟）。

## 3. 输出格式

host 日志（`DSTJIT_LOG_PATH`，对 `dstjit run` 是
`<server>/bin64/lib64/dstjit/DSTJIT_<cluster>_<shard>.log`）：

```text
1797061633.087 INFO DSTJIT_TICK n=600 avg=0.713 p50=0.265 p95=1.005 p99=3.177 max=115.015
...
1797062212.861 INFO DSTJIT_TICK_TOTAL n=17927 avg=0.315 p50=0.231 p95=0.604 p99=1.068 max=303.410
```

单位均为毫秒，保留 3 位小数；`DSTJIT_TICK` 每 600 tick 一行，
`DSTJIT_TICK_TOTAL` 在正常退出时一行。

## 4. Bench 脚本

`tools/bench-tick.sh`：

```sh
# 完整：puc + jit，各 600 s
tools/bench-tick.sh

# 冒烟
tools/bench-tick.sh --duration 30 --modes puc

# 重复两组各 2 次
tools/bench-tick.sh --runs 2
```

脚本做这些事：

1. `cargo build -p dstjit-host -p dstjit-shim -p dstjit-cli`；
2. 用 `dstjit install --from <stage>` 部署 shim/host/LuaJIT/签名，写
   `dstjit.json`，并**强制**把 `artifacts/signatures_server.json` 复制到
   运行目录（jit 组 `--skip-sign`，避免自动 sign 覆盖 hotfix 签名后
   SIGSEGV）；
3. 用 `dstjit run --vm puc|jit --skip-sign` 起服，等 `World generated`；
4. 计时 600 s，用 `dstjit cmd c_shutdown()` 干净关闭；
5. 从 host 日志抓 `DSTJIT_TICK_TOTAL`（没有则退化为窗口统计），输出
   `summary.csv` 和 p50/p95/p99 对比表。

默认从 `DSTJIT_TICK_CLUSTER`（默认 `Cluster_TickProbe`）复制出
`Cluster_TickProbe_Bench` 跑，结束后删除；源存档只读。

## 5. 真机结果

### 5.1 运行条件

- 命令：`tools/bench-tick.sh --duration 600 --modes "puc jit"`；
- 每组各一次，master-only、`shard_enabled=false`、`offline_cluster=true`、
  无玩家；
- 每次从 `Cluster_TickProbe` 复制 `Cluster_TickProbe_Bench`；
- `puc`：`--vm puc`，`DSTJIT_LUA_VM=puc`，未替换 VM；
- `jit`：`--vm jit`、`--skip-sign`，部署
  `artifacts/signatures_server.json`（sha256
  `5372181e3d308819cfad70f79ecb98d079df6b80d9333a620a6ed0b4cc0e79e0`），
  LuaJIT 使用 `artifacts/libluajit-p1a-p4-p6a.so`。

> 运行开始时 `Cluster_TickProbe` 已不存在，脚本按保底逻辑从
> `Cluster_Baseline` 做了一次只读复制重建；`Cluster_Baseline` 本身未修改。

### 5.2 结果（600 s，整段 `DSTJIT_TICK_TOTAL`）

| 组 | VM | tick 数 | avg (ms) | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| puc-1 | game / puc | 17927 | 0.315 | 0.231 | 0.604 | 1.068 | 303.410 |
| jit-1 | jit | 17942 | 0.232 | 0.151 | 0.424 | 0.857 | 259.384 |

相对差（jit 相对 puc）：

| 指标 | puc | jit | 变化 |
|---|---:|---:|---:|
| p50 | 0.231 | 0.151 | **−34.6%** |
| p95 | 0.604 | 0.424 | **−29.8%** |
| p99 | 1.068 | 0.857 | **−19.8%** |
| avg | 0.315 | 0.232 | **−26.3%** |

每个窗口（600 tick）的统计也可复算：29 个窗口，最后一窗 `n=527`（puc）
/ `n=542`（jit）。按窗口取中位：puc p50/p95/p99 =
0.227 / 0.431 / 1.009，jit = 0.147 / 0.341 / 0.611。

两组在测量开始后约 100 s 都有一个一次性的 ~260–303 ms `max` 尖峰
（puc 303.410 ms、jit 259.384 ms），同窗口的 p95/p99 没有同步抬升，
判断是周期性存档/GC 一类的一次性停顿；p50/p95/p99 不受单点尖峰影响。

### 5.3 真机验证

- puc：`World generated` 出现在启动后 15 s；`c_shutdown()` 后正常
  `Shutting down`，进程 rc=0；
- jit：`World generated` 出现在启动后 19 s；`vm: mode=jit`、
  `hotfix: installed=1`；`c_shutdown()` 后正常 `Shutting down`，进程
  rc=0，无 SIGSEGV；
- 两组 host 日志都有
  `tick-probe: tick entry wrapped status=3`、`tick-probe: first sample`
  和 29 行 `DSTJIT_TICK`；
- jit 运行前后部署的 `signatures_server.json` sha256 与
  `artifacts/signatures_server.json` 一致（`--skip-sign` 未覆盖）。

## 6. 适用边界

- 本探针测的是 **scheduler 每 tick 执行时间**（`OnTick` + `Run`），不是
  整帧全部 Lua 工作；这是 `scheduler.Update` 在本 build 的真实对应物。
- 负载是 master-only、无玩家、离线存档；有玩家/实体/mod/多 shard 时
  tick 构成会变化，不能直接外推。
- 首次 600 tick 含世界生成后的收尾，平均略高；两组同样包含。

## 7. 代码改动与测试

- `crates/dstjit-host/src/tick_probe.rs`：新增 host 探针；
- `crates/dstjit-host/src/inject.rs`：注入链末尾调用
  `tick_probe::install_if_enabled`；
- `crates/dstjit-host/src/lib.rs`：导出模块；
- `tools/bench-tick.sh`：可重复 A/B 驱动；
- `cargo test --workspace`：全绿；
- `tools/test-all.sh --skip-build`：10 步全绿（含
  `tools/check-single-impl.sh`）。
