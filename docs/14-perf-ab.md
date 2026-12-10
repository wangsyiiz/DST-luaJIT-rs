# 14 性能 A/B：mode=game vs mode=jit（master-only、空载）

- 日期：2026-12-11（Asia/Shanghai）
- 分支：`jerry/arch`
- 主机：`nproc=12`，`CLK_TCK=100`；测试期间 load average 约 0.1–0.5
- 结论口径：同机、同一 base cluster 副本、master-only、无玩家、各 600 s、每组 2 次

## 1. 方法

- 使用工作区中已存在的 `tools/run_perf_ab.sh`（#14 专用驱动，未修改脚本，未改任何 crate/源码）。
  `tools/run_dstjit12.sh` 是 #12a 验收驱动（到 `World generated` 后约 2 s 即关服），不产出 600 s CPU，故本单未用它做性能测量。
- 每次从 `Cluster_DSTJIT10_Base` 复制生成专用副本 `Cluster_DSTJIT14_Perf`，Master `server.ini` 正常
  （`is_master=true`、`server_port=10998`）；`cluster.ini` 为 `shard_enabled=false`、`offline_cluster=true`、`max_players=4`，无玩家连接。
- 部署物：`target/debug/libdstjit_shim.so`、`libdstjit_host.so`、`artifacts/liblua51ref-gcc9.so`；
  jit 组额外加载 `artifacts/libluajit-p1a-p4.so`。包装脚本在 `bin64` 内设置 `LD_PRELOAD=libdstjit_shim.so`。
- game 组：`lua_vm_type=game`、`disable_jit_when_server=true`（不替换 VM）。
- jit 组：`lua_vm_type=jit`、`disable_jit_when_server=false`。
- 指标：
  - 启动墙钟：进程启动 → `server_log.txt` 出现 `World generated`；
  - 600 s CPU：`World generated` 之后 600 s 窗口内 `/proc/<pid>/stat` 的 `utime+stime` 增量（进程级、含所有线程，`CLK_TCK=100`）；
  - 墙钟用 `time.time()` 计；600 s 到点后 `c_shutdown()` 优雅退出。
- 每组 2 次；两个样本的“中位”取两样本均值。
- 数据来源：`game:1`、`jit:1`、`game:2` 为 04:28–05:00 同一次会话完成；原 `jit:2` 在 05:08 被外部中断（未到 600 s，不计入），
  于 05:12–05:23 重跑。四次为同一主机、同一 base cluster、同一 exe（sha256 `17fdacd3…`）与同一 lib 版本。

## 2. 结果

| 指标 | game（两次） | jit（两次） | 中位差（jit − game） |
|---|---|---|---|
| 启动到 World generated (s) | 15.03 / 18.29；中位 **16.66** | 16.71 / 20.24；中位 **18.48** | **+1.82 s**（jit 慢约 10.9%） |
| 600s CPU user+sys (s) | 合计 54.01 / 53.41；中位 **53.71**<br>（user 52.71 / 52.14，sys 1.30 / 1.27） | 合计 14.53 / 14.43；中位 **14.48**<br>（user 12.76 / 12.85，sys 1.77 / 1.58） | **−39.23 s**（jit 低 73.0%，jit/game = 27.0%） |
| CPU / 墙钟 | 0.0899 / 0.0889；中位 **0.0894**（8.94%） | 0.0242 / 0.0240；中位 **0.0241**（2.41%） | **−0.0653**（绝对比例） |
| 进程存活/异常 | 2/2 存活，rc=0，无脚本错误 | 2/2 存活，rc=0，无脚本错误 | 无差异 |

原始数据（`artifacts/dstjit14/perf.csv`）：

| mode | trial | startup_s | wall_s | cpu_user_s | cpu_sys_s | cpu_total_s | cpu_wall | alive | rc |
|---|---|---|---|---|---|---|---|---|---|
| game | 1 | 15.031917 | 600.474393 | 52.71 | 1.30 | 54.01 | 0.089946 | 1 | 0 |
| game | 2 | 18.292251 | 600.479336 | 52.14 | 1.27 | 53.41 | 0.088946 | 1 | 0 |
| jit | 1 | 16.710971 | 600.528433 | 12.76 | 1.77 | 14.53 | 0.024195 | 1 | 0 |
| jit | 2 | 20.243652 | 600.383916 | 12.85 | 1.58 | 14.43 | 0.024035 | 1 | 0 |

> 两次 600 s 窗口实际墙钟为 600.38–600.53 s（含 1 s 轮询粒度），故 CPU/墙钟按各自 wall_s 计算。

## 3. 混入的非 VM 成本（说明 1）

来自各次 `dstjit.log` 的时间戳（boot → verify → hotfix/execution-error → vm）：

- **签名校验**（build_id/符号/hotfix/FDE 扫描）：boot → `verify` 每次约 **2.38–2.43 s**
  （game 2.380 / 2.400 s，jit 2.380 / 2.426 s），两模式基本相同；它在 `World generated` 之前完成，
  因此计入“启动到 World generated”，**不进入 600 s CPU 窗口**。约占启动墙钟的 12–16%。
- **LuaJIT 初始化**：jit 组在 verify 之后额外约 **0.57 s**（hotfix 定位 ~0.27 s + execution-error 定位 ~0.27 s + VM 装载/符号安装 ~0.03 s），
  也在 `World generated` 之前；相对启动约 3%，相对 600 s 窗口 < 0.1%（可忽略）。game 组无此项。
- **JIT 预热**：发生在 600 s 窗口内；本次未开启 trace/mcode 统计，无法与稳态执行分离，**不知道具体占比**。
  因此 jit 的 14.43 / 14.53 s 是“含预热”的上界，稳态应略低。
- 另外，600 s 窗口的进程级 CPU 还含 shim 常驻、网络/存档等非 Lua 成本；这些在两种模式下基本相同，不影响相对比较。

## 4. 适用范围（说明 2）

本结果是**空载**负载：master-only、单 shard、无玩家、离线 cluster、固定 base 存档与 mod 集，只反映“服务器空转 tick + 世界维护”的 CPU。
有玩家、实体/怪物增多、mod Lua 较重、网络同步较多或多 shard 时，负载构成会变化，JIT 的相对收益**不能直接外推**，需另行测量。

## 5. 结论（三行）

1. 空载 master-only 下，jit 组 600 s CPU(user+sys) 中位 **14.48 s**，game 组 **53.71 s**；jit 仅为 game 的 27.0%，CPU 下降约 **73.0%**（CPU/墙钟 8.94% → 2.41%）。
2. 启动到 `World generated` 中位 jit **18.48 s** vs game **16.66 s**，jit 慢 1.82 s（+10.9%）；其中可归因的确定性开销是 jit 初始化约 **0.57 s**，其余落在两组各自的 run-to-run 波动（game 15.03–18.29 s、jit 16.71–20.24 s）内；签名校验两模式均约 2.4 s。
3. 四次运行进程均存活、rc=0、无脚本错误；该结论**仅适用于空载 master-only**，不代表有玩家/多 shard 负载。

## 6. 复原与验收

- **原可执行文件**：原始 `dontstarve_dedicated_server_nullrenderer_x64` sha256 =
  `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`（5445856 B）。结束后已还原，sha256 与开始时一致；中间副本 `…_x64_1` 已移回。
- **部署物**：`bin64/lib64` 下无 `libdstjit_shim.so` / `libdstjit_host.so` / `liblua51ref-gcc9.so` 残留；
  `bin64` 下无 `dstjit14-*.json` / `DSTJIT_master.log` / `unsafedata`；无 `Cluster_DSTJIT14_Perf` 残留。
- **进程**：无 `dontstarve` 残留进程。
- **代码**：未修改任何 crate/源码。`git status` 新增 `docs/14-perf-ab.md`；
  另有任务开始前即存在的未跟踪项 `artifacts/dstjit14/`（运行日志/CSV）与 `tools/run_perf_ab.sh`（#14 驱动脚本），均非本次代码改动。
