# #10 host.inject() 接线 + 真专服冒烟（mode=game）报告

日期：2026-12-11（Asia/Shanghai）
工作区：`/home/jerry/orca/workspaces/DST-luaJIT-rs/arch`（分支 `jerry/arch`）
目标：在真专服上看到注入日志并起到 `World generated`，VM 保持 `game`，
确认“注入本身不影响游戏”。

## 1. 代码接线（`crates/dstjit-host/src/inject.rs`）

主链按派工单写死为：

```
1 日志头        shim: boot: shim loaded / host: hook: chdir installed / inject: triggered
2 配置          config::load()（DSTJIT_CONFIG > exe 同目录 dstjit.json > 默认），回显 effective_line()
3 sentinel      armed ⇒ 写 skipped、本次不装 chdir 钩子并直接返回；正常退出由 atexit 删除
4 免费自检      dstjit_sig::verify_binary() 源码内联调用（不 fork/exec）：
                build_id（exe sha256 前 16 位 vs signatures.build_id.sha16）
                + pattern 唯一 + FDE 入口 + 双锚距离
5 game          不装 Env/API 钩，只写 vm: mode=game (no api replacement)
6 jit           TODO(#11) 处调用 dstjit-vm 的 state_create 初始化（本单未启用）
7 正常退出      atexit 删除 sentinel
```

本单实际改动点：

- 抽出纯决策 `mode_for(config, verify_ok)`：**自检失败一律 game**，
  否则 `disable_jit_when_server` 优先，其次 `lua_vm_type`。
- 抽出 `self_check()`：只调用 `dstjit_sig::verify_binary()`，成功写 INFO、
  失败写 **ERROR + 原因**，绝不阻止启动。
- 自检失败时仍继续启动（`mode=game`），不返回错误、不影响 `chdir` 转发。
- `chdir_hook` 在 trampoline 尚未发布（安装窗口极短竞态）时直接调
  `libc::chdir`，**任何情况下都不返回 -1**，避免注入改变游戏行为。
- `mode=jit` 分支保留 `// TODO(#11)`，本单不 dlopen LuaJIT、不替换任何 API。
- 新增 4 个纯单测覆盖模式选择（game / disable_jit / 自检失败 / 已验证 jit）。

## 2. 真专服部署方式

目标：`/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64`
（原 exe sha256 = `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`）。

按 `docs/03-injection.md` §8.5 的 wrapper 方式：

1. 备份原 exe：`dontstarve_dedicated_server_nullrenderer_x64` →
   `dontstarve_dedicated_server_nullrenderer_x64_1`。
2. 原名放 wrapper：

```bash
#!/bin/bash
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$DIR" || exit 1
export LD_LIBRARY_PATH="$DIR/lib64${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_PRELOAD="$DIR/lib64/libdstjit_shim.so${LD_PRELOAD:+:$LD_PRELOAD}"
export DSTJIT_LOG_PATH="$DIR/DSTJIT_master.log"
exec "$DIR/dontstarve_dedicated_server_nullrenderer_x64_1" "$@"
```

3. 部署 `target/debug/libdstjit_shim.so`、`target/debug/libdstjit_host.so`
   到 `bin64/lib64/`；`dstjit.json` 放 exe 同目录：

```json
{
  "lua_vm_type": "game",
  "disable_jit_when_server": true,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "/home/jerry/orca/workspaces/DST-luaJIT-rs/arch/artifacts/signatures_server.json",
  "sentinel_dir": "/home/jerry/source/dst-server/bin64/unsafedata"
}
```

4. 启动命令（只起 master，不进 caves）：

```bash
cd /home/jerry/source/dst-server/bin64
SteamAppId=322330 SteamGameId=322330 \
  ./dontstarve_dedicated_server_nullrenderer_x64 \
  -console -cluster Cluster_DSTJIT10_RealExp -shard Master
```

5. 停止：`-console` 下向 stdin 写 `c_shutdown()`，进程正常退出（exit=0），
   日志出现自己的 `Shutting down`，sentinel 由 atexit 删除。

存档：**没有动任何现有 cluster**。把任务现有 `Cluster_DSTJIT10_Base`
复制成三份专用副本后运行（`cp -a`，原目录只读）：

| 用例 | cluster |
|---|---|
| 对照组（无注入） | `Cluster_DSTJIT10_RealBase` |
| 实验组（LD_PRELOAD 注入） | `Cluster_DSTJIT10_RealExp` |
| fail-safe 组（坏 build_id） | `Cluster_DSTJIT10_RealFail` |

三份副本使用同一个存档（session `0B781279B7F52E1E`，seed `584788228`）。

## 3. 冒烟结果总表

| 用例 | 注入 | 退出码 | World generated | 正常停 | sentinel 残留 | 启动→World generated 墙钟 |
|---|---|---|---|---|---|---|
| baseline | 无 | 0 | 命中 | 是 | 否 | **12.29 s** |
| injected | shim + host，自检 ok | 0 | 命中 | 是 | 否 | **13.47 s** |
| failsafe | shim + host，自检 FAILED | 0 | 命中 | 是 | 否 | **13.16 s** |

三组 `server_log.txt` 均为 273 行；对关键行做归一化（cluster 名/时间/PID）后，
**baseline vs injected、baseline vs failsafe 的 diff 均为空**：

```
PersistRootStorage is now .../CLUSTER/Master/
Starting Up
Version: 765779
Command Line Arguments: -console -cluster CLUSTER -shard Master
AppVersion::GetArchitecture() x64
LOADING LUA
LOADING LUA SUCCESS
Reset() returning
LOADING LUA
LOADING LUA SUCCESS
Loading world: session/0B781279B7F52E1E/0000000009
World generated on build 765779 with save version: 5.27, using seed: 584788228
Reset() returning
Shutting down
```

三组日志都没有 `LUA ERROR` / `stack traceback` / `attempt to` / 崩溃行。

## 4. 日志原文

### 4.1 实验组 DSTJIT 日志（全文）

```
1796922967.296 INFO boot: shim loaded
1796922967.296 INFO config: lua_vm_type=game disable_jit_when_server=true fail_safe=run_game_and_log_error sentinel_dir=/home/jerry/source/dst-server/bin64/unsafedata log_level=info signatures=/home/jerry/orca/workspaces/DST-luaJIT-rs/arch/artifacts/signatures_server.json
1796922967.299 INFO hook: chdir installed at 0x7a2cd64eb450
1796922967.302 INFO inject: triggered by ../data
1796922967.362 INFO exe: /home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1 sha256=17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67 size=5445856
1796922969.476 INFO verify: build_id=17fdacd3f5f6601f check=ok symbols=96 fde=91
1796922969.476 INFO vm: mode=game (no api replacement)
1796922969.476 INFO sentinel: alive at /home/jerry/source/dst-server/bin64/unsafedata/dstjit.alive
```

自检耗时 `1796922969.476 - 1796922967.302 = 2.174 s`（进程内，读 5.4 MB exe +
96 个 pattern + `.eh_frame`）。`check=ok` 的 build_id 与 exe sha256 前 16 位一致。

### 4.2 实验组游戏日志（关键片段）

```
[00:00:00]: PersistRootStorage is now /home/jerry/.klei//DoNotStarveTogether/Cluster_DSTJIT10_RealExp/Master/
[00:00:00]: Starting Up
[00:00:00]: Version: 765779
[00:00:00]: Command Line Arguments: -console -cluster Cluster_DSTJIT10_RealExp -shard Master
[00:00:03]: LOADING LUA
[00:00:04]: LOADING LUA SUCCESS
[00:00:06]: Loading world: session/0B781279B7F52E1E/0000000009
[00:00:13]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:16]: Reset() returning
[00:00:19]: Shutting down
```

### 4.3 对照组游戏日志（关键片段）

```
[00:00:00]: PersistRootStorage is now /home/jerry/.klei//DoNotStarveTogether/Cluster_DSTJIT10_RealBase/Master/
[00:00:00]: Starting Up
[00:00:00]: Version: 765779
[00:00:00]: Command Line Arguments: -console -cluster Cluster_DSTJIT10_RealBase -shard Master
[00:00:01]: LOADING LUA
[00:00:02]: LOADING LUA SUCCESS
[00:00:04]: Loading world: session/0B781279B7F52E1E/0000000009
[00:00:13]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:15]: Reset() returning
[00:00:17]: Shutting down
```

wall clock 差约 1.2 s，主要来自注入侧 2.2 s 自检与启动阶段的抖动；
两组 `World generated` 都落在进程内 `[00:00:13]`，世界生成关键行完全一致。

### 4.4 fail-safe 组（坏 build_id）DSTJIT 日志（全文）

配置把 `signatures` 指向 `dstjit10-bad-signatures.json`（真实库副本，仅把
`build_id` 改成 `0000000000000000+0000000000000000`）：

```
1796922986.441 INFO boot: shim loaded
1796922986.442 INFO config: lua_vm_type=game disable_jit_when_server=true fail_safe=run_game_and_log_error sentinel_dir=/home/jerry/source/dst-server/bin64/unsafedata log_level=info signatures=/home/jerry/source/dst-server/bin64/dstjit10-bad-signatures.json
1796922986.445 INFO hook: chdir installed at 0x7751c74eb450
1796922986.447 INFO inject: triggered by ../data
1796922986.505 INFO exe: /home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64_1 sha256=17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67 size=5445856
1796922988.644 ERROR verify: build_id=0000000000000000 check=FAILED reason=build_id mismatch: db=0000000000000000 exe=17fdacd3f5f6601f
1796922988.644 INFO vm: mode=game (no api replacement)
1796922988.644 INFO sentinel: alive at /home/jerry/source/dst-server/bin64/unsafedata/dstjit.alive
```

该组游戏日志同样在 `[00:00:13]` 出现：

```
[00:00:06]: Loading world: session/0B781279B7F52E1E/0000000009
[00:00:13]: World generated on build 765779 with save version: 5.27, using seed: 584788228
[00:00:19]: Shutting down
```

⇒ **check 失败时 ERROR 写清原因，进程仍按 game 起步并起到 World generated**。

## 5. 还原与现场检查

- 原 exe 已恢复：`_x64_1` → `dontstarve_dedicated_server_nullrenderer_x64`；
  恢复后 sha256 仍为 `17fdacd3f5f6601f8a3ba95e0b0324db8d0164fdc8da01f12dc7da1a950eaf67`，
  `file` 仍为原 ELF PIE。
- `bin64/lib64/libdstjit_shim.so`、`bin64/lib64/libdstjit_host.so`、
  `dstjit.json`、`dstjit-fail.json`、`dstjit10-bad-signatures.json`、
  `DSTJIT_master.log`、`unsafedata/` 均已删除；没有 `_x64_1` 残留，无服务进程。
- 现有 cluster 未被写入：只读取 `Cluster_DSTJIT10_Base` 后复制到
  `Cluster_DSTJIT10_RealBase/RealExp/RealFail`；三份副本保留作为日志证据。
- `git status`：本单开始时工作区已有 #6–#9 的 40 项未提交改动（同一任务链），
  本单只新增/修改 `crates/dstjit-host/src/inject.rs` 与
  `docs/10-inject-real-report.md`；构建产物在 `target/`、日志在 `*.log`
  均被 `.gitignore` 忽略，没有新增构建垃圾进入 git。

## 6. 测试与静态检查

- `cargo test`：全部通过（18 个 `test result: ok`，含 host 13 项、
  shim e2e 5 项、sig golden/verify、vm state_create 等；0 failed）。
- `cargo clippy -p dstjit-host --all-targets`：`inject.rs` 无任何 warning。
  仅剩 `crates/dstjit-host/src/lib.rs:22` 一个**既有** `redundant_closure`
  warning（本单未改该文件）以及 workspace/Cargo manifest 的既有 unused 提示。

## 7. 边界（本单明确未做）

- 未替换任何 Lua API、未 dlopen LuaJIT、未进入 `mode=jit`；
  #11 在 `mode=jit` 分支接 `dstjit-vm` state_create。
- 未改游戏数据、未改存档内容；只用副本启动 master，未起 caves。
- 自检是**纯离线**调用（同进程读文件 + 解析），没有起子进程。
