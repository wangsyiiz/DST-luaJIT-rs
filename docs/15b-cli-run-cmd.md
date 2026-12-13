# 15b · CLI 第二段：run（多 shard + --vm）与 cmd（控制台通道）

本单实现 `docs/12-cli-and-image.md` A1/A2/A4/A5 的进程与控制台部分；不做 `mod`/Docker，
也不做运行期 VM 热切换（VM 只在启动时选）。

## 1. cluster / shard 发现

输入服务器根目录 `<dir>` 与可选 `--cluster`：

- cluster 根目录 = `<dir>/DoNotStarveTogether/<name>`，必须含 `cluster.ini`。
- 未给 `--cluster` 时要求恰好一个候选；0 个或多个都退出 2 并列出候选。
- `--cluster` 可以写名字，也可以写一个含 `cluster.ini` 的路径。
- shard = cluster 根目录下每个含 `server.ini` 的子目录，shard 名 = 目录名；
  不预设 `master`/`caves` 之类的名字。
- `[SHARD] is_master=true` 标记主 shard（读 `server.ini`）。

选择规则：

| `--shard` | 结果 |
|---|---|
| 省略 / `all` | 全部 shard |
| `<name>` | 精确匹配目录名 |
| `master` | 唯一的 `is_master=true`；找不到或不止一个退出 2 并列出候选 |
| 其它名字 | 退出 2，并列出全部候选（带 `is_master=true` 标注） |

## 2. `dstjit run`

```sh
dstjit run --dir /srv/dst
dstjit run --dir /srv/dst --cluster MyCluster --shard master --vm jit
dstjit run --dir /srv/dst --shard all --skip-sign -- --foo bar
dstjit run --dir /srv/dst --no-console
```

参数：

- `--cluster <name>`：缺省取唯一 cluster。
- `--shard <name>|master|all`：缺省 all。
- `--vm jit|puc`：覆盖 `dstjit.json`；缺省读配置，再缺省 `jit`。
- `--skip-sign`：跳过 sign+check。
- `--no-console`：不建 FIFO，子进程 stdin 接 `/dev/null`。
- `--` 之后的参数原样追加到每个 shard 的命令行。

每个 shard 的启动形态：

```text
<dir>/bin64/dontstarve_dedicated_server_nullrenderer_x64 \
  -shard <name> -conf_dir <cluster-root> -cluster <cluster> [透传参数...]
```

入口是 15a 的 wrapper 时自然走 wrapper；否则直接启动入口本身。

传给子进程的环境：

```text
DSTJIT_LUA_VM=jit|puc          # 本单新增的 host 覆盖
DSTJIT_LOG_PATH=<dir>/bin64/lib64/dstjit/DSTJIT_<cluster>_<shard>.log
DSTJIT_CONFIG=<dir>/bin64/lib64/dstjit/dstjit.json
```

### 2.1 VM 优先级（host 侧）

`dstjit-host` 的配置读取顺序变为：

1. 环境变量 `DSTJIT_LUA_VM`（`jit` / `puc` / `game`，大小写与别名同 `LuaVmType::parse`）；
2. `dstjit.json` 的 `lua_vm_type`（也兼容 CLI 写的 `LuaVmType`）；
3. 内置默认 `jit`。

非法 `DSTJIT_LUA_VM` 不生效，保留文件值，并在 host 日志里追加一条错误。
`run --vm` 最终通过该环境变量传给子进程；`--vm` 优先于 `dstjit.json`。

### 2.2 sign + check（fail-safe）

除非 `--skip-sign`，run 先对当前真身（wrapper 存在时取 `*_1`）执行 sign+check：

- 输入：`DSTJIT_REF_JSON` / `DSTJIT_REF_SO` / `DSTJIT_CLUES`，缺省为仓库 refbuild
  产物与 `clues_server.json`。
- 先在 `signatures_server.json.staging` 落盘并 verify；通过后才把旧库改名为
  `signatures_server.json.prev` 并切换。
- 任一阶段失败只打印 WARN 并把本轮 VM 降为 `puc`，不阻止起服；不留下部分写入的签名库。

### 2.3 日志、通道与信号

- 每个 shard 一行启动回显：
  `shard=<name> vm=<vm> log=<path> channel=<path|none>`。
- 子进程 stdout/stderr 同时写 `DSTJIT_<cluster>_<shard>.log` 并打印到前台，前缀
  `[<cluster>/<shard>]`。
- 无 `--no-console` 时创建 FIFO
  `<dir>/bin64/lib64/dstjit/console.<cluster>.<shard>`；后台线程把写入内容转发到该
  shard 的 stdin。run 退出（正常或异常）时清理这些 FIFO。
- `SIGINT` / `SIGTERM` 转发给所有仍存活的子进程。
- 任一 shard 非 0：run 立即向其余 shard 发 `SIGTERM`，等全部退出后返回首个非 0
  子进程码；全部 0 则返回 0。信号退出码按 `128+signal` 处理。

## 3. `dstjit cmd`

```sh
dstjit cmd "c_say hello" --dir /srv/dst
dstjit cmd c_say hello --dir /srv/dst --shard all --wait --timeout 5s
dstjit cmd c_save --dir /srv/dst --shard master --wait --strict --timeout 500ms
dstjit cmd --text-file - --dir /srv/dst --wait -- <lua>
```

- 位置参数用空格连接成一行并补换行。
- `--text-file <path|->` 从文件或 stdin 读取 Lua（长串避免被 shell 拆），与位置参数二选一；
  末尾换行会被去掉后再补一个换行。
- `--dir` 省略时取 `$DSTJIT_DIR`，再省略取当前目录。
- `--cluster` 规则同 run；`--shard` 缺省 **master**（15c 订正），广播必须显式
  `--shard all`。
- 通道路径：`<dir>/bin64/lib64/dstjit/console.<cluster>.<shard>`。
- 写 FIFO 使用非阻塞打开；通道不存在、不是 FIFO、或没有 run 在读取 → 退出 2，并提示
  `console channel not found; start the server with dstjit run`，不假装成功。
- `--shard all` 逐 shard 发送并逐条回报 `sent shard=<name> channel=<path>`。
- `--wait`：发送前记录该 shard 日志偏移，发送后轮询新增行到超时；有输出就带
  `[<cluster>/<shard>]` 前缀打印。超时打印 `no output` 并返回 0；加 `--strict`
  时超时返回 4。
- `--timeout` 接受 `5s`、`500ms` 或裸秒数，默认 `5s`。
- `--marker <text>`：隐含 `--wait`，只在新增日志里等待包含该 marker 的行（跳过控制台
  回显行），命中后把整行放进 `lines`；用于 serve 的玩家查询回执。
- `--json`：每个 shard 输出一行 JSON，成功为
  `{"ok":true,"shard":"Master","returncode":0,"lines":["..."]}`；通道缺失为
  `{"ok":false,"shard":"Master","error":"console channel not found"}`，退出码语义不变。

## 4. 退出码

| 码 | 含义 | 场景 |
|---|---|---|
| 0 | 成功 | run 全部 shard 为 0；cmd 发送成功（`--wait` 超时非 strict 也算 0） |
| 2 | 参数/cluster/shard/通道错误 | cluster 不唯一、shard 不存在、通道不存在 |
| 4 | `cmd --strict` 等待超时 | 发送成功但超时无输出 |
| 5 | 安装/权限/环境失败 | 入口缺失、日志目录不可写、FIFO 创建失败、启动子进程失败 |
| 其它 | run 的子进程退出码 | 首个非 0 shard 的码原样返回；信号退出为 `128+signal` |

## 5. 明确行为

- `--no-console` 时子进程 stdin 是 `/dev/null`；需要控制台命令时不要加该参数。
- 一个 shard 非 0 会触发其余 shard 收 `SIGTERM`，避免 run 永久等待仍在读 stdin 的进程。
- 本单不做 VM 热切换；`DSTJIT_LUA_VM` 只在 host 启动、读配置时生效一次。
