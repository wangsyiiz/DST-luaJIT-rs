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

host 日志（`DSTJIT_LOG_PATH`，对 `dstjit run`/`serve` 是
`<server>/bin64/lib64/dstjit/DSTJIT_<cluster>_<shard>.log`）：

```text
1797061633.087 INFO DSTJIT_TICK shard=Master n=600 avg=0.713 p50=0.265 p95=1.005 p99=3.177 max=115.015
...
1797062212.861 INFO DSTJIT_TICK_TOTAL shard=Master n=17926 avg=0.306 p50=0.224 p95=0.573 p99=1.047 max=301.962
```

单位均为毫秒，保留 3 位小数；`DSTJIT_TICK` 每 600 tick 一行，
`DSTJIT_TICK_TOTAL` 在正常退出时一行。

## 4. 控制台数据流与接口

```text
host tick_probe
  -> DSTJIT_<cluster>_<shard>.log（DSTJIT_TICK / DSTJIT_TICK_TOTAL）
  -> serve 每 shard tail 线程（增量偏移读取，环形缓冲默认 600 条）
  -> GET /api/tick?shard=<name>
  -> 前端控制台
```

serve 只为它启动的 shard 建 tail 线程；探针关闭时不建线程、不保留数据。
每 600 tick 的窗口进入 `series`，`window` 是 `series` 最后一条，
`DSTJIT_TICK_TOTAL` 单独保存到 `total`（正常退出才有）。

### 4.1 `GET /api/tick`

```json
{
  "enabled": true,
  "shards": [
    {
      "shard": "Master",
      "window": {"t": 1797067449, "n": 600, "avg": 0.723, "p50": 0.246, "p95": 1.018, "p99": 3.559, "max": 118.256},
      "series": [
        {"t": 1797067449, "n": 600, "avg": 0.723, "p50": 0.246, "p95": 1.018, "p99": 3.559, "max": 118.256}
      ],
      "total": {"t": 1797067457, "n": 797, "avg": 0.609, "p50": 0.24, "p95": 0.975, "p99": 3.303, "max": 118.256}
    }
  ]
}
```

- `?shard=<name>` 过滤单个 shard；缺省返回全部。
- 探针未开启：HTTP 200，`{"enabled": false, "shards": []}`（不是 404）。
- 未知 shard：HTTP 200，`{"enabled": true, "shards": []}`。
- `total` 尚未出现时为 `null`；此时 bench 用 `series` 最后一条退化为汇总。

`GET /api/state` 增加 `"tick_probe": true|false`。

### 4.2 开关

- `dstjit.json`：`"tick_probe": true|false`，默认 `false`；键名/默认值只在
  `dstjit-host` 的 `UI_FIELDS` 里定义，`/api/config/schema` 直接复用。
- `dstjit serve --tick-probe`：本次 serve 强制开启（覆盖配置）；
  `--tick-probe=false` 可强制关闭。
- `--tick-history N`：每 shard 环形缓冲条数，默认 600。
- serve 开启时给子进程注入 `DSTJIT_TICK_PROBE=1`；关闭时不下发该变量。

## 5. Bench 脚本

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
3. 起 `dstjit serve --tick-probe --tick-history 2000`，通过
   `/api/server/start` 起 `vm=puc|jit` 的 Master shard，等 `/api/logs`
   出现 `World generated`；
4. 计时 600 s，通过 `/api/console/cmd` 发 `c_shutdown()` 干净关闭；
5. 从 `GET /api/tick?shard=Master` 取 `total`（没有则取 `series` 最后一条），
   输出 `summary.csv` 和 p50/p95/p99 对比表；**不再 grep host 日志**。

默认从 `DSTJIT_TICK_CLUSTER`（默认 `Cluster_TickProbe`）复制出
`Cluster_TickProbe_Bench` 跑，结束后删除；源存档只读。

## 6. 真机结果

### 6.1 运行条件

- 命令：`tools/bench-tick.sh --duration 600 --modes "puc jit"`；
- 每组各一次，master-only、`shard_enabled=false`、`offline_cluster=true`、
  无玩家；
- 每次从 `Cluster_TickProbe` 复制 `Cluster_TickProbe_Bench`；
- 起服方式：`dstjit serve --tick-probe --tick-history 2000`，
  最终数据从 `GET /api/tick?shard=Master` 读取；
- `puc`：`--vm puc`，`DSTJIT_LUA_VM=puc`，未替换 VM；
- `jit`：`--vm jit`、`--skip-sign`，部署
  `artifacts/signatures_server.json`（sha256
  `5372181e3d308819cfad70f79ecb98d079df6b80d9333a620a6ed0b4cc0e79e0`），
  LuaJIT 使用 `artifacts/libluajit-p1a-p4-p6a.so`。

> 运行开始时 `Cluster_TickProbe` 已不存在，脚本按保底逻辑从
> `Cluster_Baseline` 做了一次只读复制重建；`Cluster_Baseline` 本身未修改。

### 6.2 结果（600 s，整段 `DSTJIT_TICK_TOTAL`）

| 组 | VM | tick 数 | avg (ms) | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| puc-1 | game / puc | 17926 | 0.306 | 0.224 | 0.573 | 1.047 | 301.962 |
| jit-1 | jit | 17944 | 0.188 | 0.119 | 0.350 | 0.668 | 238.670 |

相对差（jit 相对 puc）：

| 指标 | puc | jit | 变化 |
|---|---:|---:|---:|
| p50 | 0.224 | 0.119 | **−46.9%** |
| p95 | 0.573 | 0.350 | **−38.9%** |
| p99 | 1.047 | 0.668 | **−36.2%** |
| avg | 0.306 | 0.188 | **−38.6%** |

每个窗口（600 tick）的统计也可从 `/api/tick` 的 `series` 复算：29 个窗口，
最后一窗 `n=526`（puc）/ `n=544`（jit）。按窗口取中位：puc p50/p95/p99 =
0.220 / 0.416 / 0.983，jit = 0.116 / 0.277 / 0.528。

两组都出现了一次性的 ~239–302 ms `max` 尖峰
（puc 301.962 ms、jit 238.670 ms），同窗口的 p95/p99 没有同步抬升，
判断是周期性存档/GC 一类的一次性停顿；p50/p95/p99 不受单点尖峰影响。

### 6.3 真机验证

- puc：`World generated` 出现在启动后 13 s；`c_shutdown()` 后正常
  `Shutting down`，进程 rc=0；
- jit：`World generated` 出现在启动后 18 s；`vm: mode=jit`、
  `hotfix: installed=1`；`c_shutdown()` 后正常 `Shutting down`，进程
  rc=0，无 SIGSEGV；
- 两组 host 日志都有
  `tick-probe: tick entry wrapped status=3`、`tick-probe: first sample`
  和 29 行 `DSTJIT_TICK`；
- jit 运行前后部署的 `signatures_server.json` sha256 与
  `artifacts/signatures_server.json` 一致（`--skip-sign` 未覆盖）。

## 7. 适用边界

- 本探针测的是 **scheduler 每 tick 执行时间**（`OnTick` + `Run`），不是
  整帧全部 Lua 工作；这是 `scheduler.Update` 在本 build 的真实对应物。
- 负载是 master-only、无玩家、离线存档；有玩家/实体/mod/多 shard 时
  tick 构成会变化，不能直接外推。
- 首次 600 tick 含世界生成后的收尾，平均略高；两组同样包含。

## 8. 代码改动与测试

- `crates/dstjit-host/src/tick_probe.rs`：新增 host 探针；
- `crates/dstjit-host/src/inject.rs`：注入链末尾调用
  `tick_probe::install_if_enabled`；
- `crates/dstjit-host/src/lib.rs`：导出模块；
- `crates/dstjit-host/src/config.rs`：`tick_probe` 配置键与 schema；
- `crates/dstjit-cli/src/serve/tick.rs`：日志解析、环形缓冲、tail 线程；
- `crates/dstjit-cli/src/serve/api.rs`：`GET /api/tick`；
- `crates/dstjit-cli/src/serve/state.rs`：`/api/state.tick_probe`；
- `crates/dstjit-cli/src/serve/process.rs` / `run.rs`：子进程
  `DSTJIT_TICK_PROBE=1` 注入；
- `tools/bench-tick.sh`：从 `/api/tick` 取数的 A/B 驱动；
- `tools/check-tick-probe.py`：假 serve + 假日志的机械验收；
- `cargo test --workspace`：全绿；
- `tools/test-all.sh --skip-build`：11 步全绿（含
  `tools/check-tick-probe.py` 与 `tools/check-single-impl.sh`）。

机械验收：

```sh
python3 tools/check-tick-probe.py
```

断言内容：`/api/tick` 的 `window` 与日志最后一行逐字段相等；环形缓冲上限；
`total` 独立；`tick_probe=false` 时日志无 `DSTJIT_TICK`、接口返回
`enabled:false`、`/api/state.tick_probe=false`。
