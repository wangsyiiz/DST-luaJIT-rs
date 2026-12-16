# 19. `dstjit serve`：Web 控制台后端（17a）

`dstjit serve` 是 Web 控制台的**后端进程**：提供 JSON API、受控实例启停、
1s 指标采样、模组管理、日志读取，并托管前端（默认内嵌构建产物，可用
`--static-dir` 覆盖）。前端在 17b，
本单不做页面。

无登录、无鉴权（老板要求）。默认只监听回环地址：

```sh
dstjit serve --dir /srv/dst \
  [--bind 127.0.0.1:8087] \
  [--static-dir ./web/dist] \
  [--history 600]
```

| 选项 | 缺省 | 说明 |
| --- | --- | --- |
| `--dir` | 必填 | DST 专服安装根目录（与 `run`/`mod` 相同） |
| `--bind` | `127.0.0.1:8087` | `IP:PORT`；只写 IP 时补 `:8087` |
| `--static-dir` | 无（使用内嵌前端） | 可选磁盘覆盖：前端 `dist` 目录；`GET /` 返回其中的 `index.html` |
| `--history` | `600` | 指标环形缓冲点数（每秒一点） |
| `--advertise-ip` | 自动探测 | `/api/connect` 对外公布的 IP |

**安全提示**：绑定非回环地址（如 `--bind 0.0.0.0:8087`）时，启动日志会打印
一条 `WARN`。因为没有登录，任何能访问该端口的人都能启停专服、改模组。
对外暴露请自行加反向代理鉴权或防火墙。

## API

所有响应均为 JSON（静态文件与“前端未构建”例外）。错误响应统一为
`{"error":"..."}`，并带对应 HTTP 状态码（400/404/409/500）。

| 方法 | 路径 | 请求 | 响应 |
| --- | --- | --- | --- |
| GET | `/api/health` | - | `{ok, version, uptime_s}` |
| GET | `/api/state` | - | `{running, pids, vm, cluster, dir, uptime_s, last_exit, tick_probe, metrics_active, run_id}` |
| GET | `/api/metrics?window=600` | `window` 秒 | `{samples:[{t,cpu_pct,rss_kb,shards:[{name,cpu_pct,rss_kb,cores:[{core,cpu_pct}]}]}], interval_s:1}` |
| GET | `/api/system` | - | `{mem_total_kb, cpu_count}`（请求时读 `/proc`） |
| GET | `/api/connect` | - | `{cluster, world_name, ip, port, command, max_players, shard}` |
| POST | `/api/server/start` | `{vm:"jit"\|"puc", shards?:["Master","Caves"], shard?:"all"\|"master"\|"<name>", cluster?, skip_sign?}` | `{ok, running, pids, shards, vm, cluster}` |
| POST | `/api/server/stop` | `{graceful?:true, timeout_s?:10, shards?:["Caves"]}` | `{ok, last_exit, shards}` |
| GET | `/api/logs?shard=<name>&lines=200` | - | `{lines:[...]}` |
| GET | `/api/mods` | - | `{mods:[{id,name,size_kb,enabled,installed}]}` |
| POST | `/api/mods/add` | `{id, enable?:bool, shard?:...}` | 单条 mod 记录 + `enabled_now` |
| GET | `/api/mods/queue` | - | `{running,pending,recent,stats}` |
| POST | `/api/mods/queue` | `{action:"download"\|"update", ids?:[...], all?:true}` | `202 {queued,pending}` |
| DELETE | `/api/mods/queue/{id}` | - | 取消未开始的项 |
| DELETE | `/api/mods/queue` | - | 清空待办（不打断运行项） |
| DELETE | `/api/mods/{id}?purge_overrides=true&shard=...` | - | `{ok,id,removed,purged}` |
| GET | `/api/players?shard=all` | `shard` 可选 | `{shards, players:[{shard,...}], errors}` |
| POST | `/api/players/give` | `{userid, prefab, count?, shard?}` | `{result, userid, prefab, count, shard}` |
| POST | `/api/players/kick` | `{userid, shard?}` | `{result, userid, shard}` |
| GET | `/api/items` | - | `{count, items:[...]}`（详见 docs/24） |
| GET | `/api/schedules` | - | `{schedules:[...]}`（详见 docs/25） |
| POST | `/api/schedules` | `{name, cron, script, target, enabled?}` | 新记录 |
| PUT/DELETE | `/api/schedules/{id}` | 部分字段 / - | 记录 / `{ok:true}` |
| POST | `/api/schedules/{id}/run` | - | `{status, error}` |
| GET | `/api/schedules/preview?cron=&count=3` | - | `{next:[unix,...]}` |
| GET | `/api/plugins` | - | `{plugins:[]}`（v1 无插件） |

### 状态字段

- `running`：当前是否有存活 shard（`try_wait` 回收后判断）。
- `pids`：`shard → pid`；停止后为空对象。
- `vm` / `cluster`：当前实例值；停止后保留最近一次的值。
- `dir`：`--dir` 绝对化后的路径。
- `uptime_s`：`/api/health` 的是 serve 进程运行秒数；`/api/state` 的是
  当前实例运行秒数（停止后为 0）。
- `last_exit`：`{shard, code, signal, at, reason}`。`reason` 为
  `exited`（自行退出）或 `stopped`（由 stop 终止）。从未退出时为 `null`。
- `metrics_active`：指标采样线程当前是否运行，与 `running` 一致：实例启动后为
  `true`，stop 或进程自行退出后为 `false`。
- `run_id`：每次成功 start 递增的运行标识；从未启动为 `0`。前端用它区分
  两轮运行，保证重启后不显示上一轮曲线。

### 日志

`/api/logs` 读取 `<install>/bin64/lib64/dstjit/DSTJIT_<cluster>_<shard>.log`
的最后 `lines` 行（默认 200，最大 10000）。文件不存在时返回空数组，不报 500。

## 指标口径

指标采样**完全跟随受控实例**：serve 启动时不开线程；`/api/server/start`
成功、受控实例进入 running 时清空上一轮缓冲并立刻开采样线程，之后每
**1s** 采样一次（与是否有 `/api/metrics` 请求无关）。`stop` 成功或进程
自行退出时只停止采样线程，**保留**本轮环形缓冲，页面上的曲线冻结在停机前；
下一次 `start` 时再清空，从 0 重新累积。采样时**逐 shard** 读取当前存活
实例的子进程：

- 每个 shard 的 **CPU%**：读该 pid 的 `/proc/<pid>/stat` 的
  `utime + stime`（clock ticks），对两次采样求差，按
  `Δticks / HZ / Δt * 100` 归一。`HZ` 取
  `sysconf(_SC_CLK_TCK)`（通常 100）。**相对单核**：跑满一个核是 100%。
- 每个 shard 的 **rss_kb**：读该 pid 的 `/proc/<pid>/status` 的 `VmRSS`。
- 每个 shard 的 **cores**：遍历 `/proc/<pid>/task/*/stat`，按线程的
  `processor` 汇总 `utime+stime` 增量，得到每个核的单核百分比，按核心号升序。
- 样本顶层 `cpu_pct` / `rss_kb` 保留，等于本样本 `shards` 各条目之和。
- `shards` 按 shard 名排序。进程退出后的下一条样本里该 shard 自然消失，
  不补 0；pid 刚起/刚退、读不到时该 shard 跳过本条样本，不报错。
- **t**：Unix 秒。**interval_s**：固定 1。

示例：

```json
{"interval_s": 1,
 "samples": [{"t": 1795633475,
              "cpu_pct": 42.5, "rss_kb": 524288,
              "shards": [{"name": "Caves", "cpu_pct": 12.4, "rss_kb": 124288},
                         {"name": "Master", "cpu_pct": 30.1, "rss_kb": 400000}]}]}
```

环形缓冲容量由 `--history` 决定（默认 600 点 ≈ 10 分钟）。`window` 只
过滤返回的采样点，不改变缓冲容量。采样只在实例 running 时进行：实例未
启动过时 `/api/metrics` 返回空数组；停机后返回停机前保留的样本。

## 系统信息

`GET /api/system` 在处理请求时读取 `/proc/meminfo` 的 `MemTotal` 与
`/proc/stat` 的 `cpuN` 行数，返回 `{mem_total_kb, cpu_count}`；不做启动
缓存，前端在页面加载时调用一次即可。

## 连接信息

`GET /api/connect` 读取当前 cluster 的 `cluster.ini` / master shard 的
`server.ini`：

- `world_name`：`[NETWORK] cluster_name`，缺失回退 cluster 目录名；
- `max_players`：`[GAMEPLAY] max_players`，缺省 6；
- `port`：master shard 的 `[SHARD] master_port`，缺失回退
  `[NETWORK] master_port`，再缺省 10998；
- `ip`：`--advertise-ip`，否则自动探测默认路由出口 IPv4；
- `command`：`c_connect("<ip>", <port>)`；
- `shard`：master shard 名。

## 启停语义

- **单实例**：同一时刻只允许一个受控实例。已在运行时再次 `start` 返回
  `409 Conflict`。
- **启动**：复用 `run`/`cluster` 的语义：
  - 入口 `<install>/bin64/dontstarve_dedicated_server_nullrenderer_x64`；
  - 若入口是 dstjit wrapper，则用 `_1` 真身做签名，但仍执行 wrapper；
  - 每个 shard 执行 `入口 -shard <name> -conf_dir <cluster> -cluster <name>`；
  - 环境变量 `DSTJIT_LUA_VM=<jit|puc>`、`DSTJIT_LOG_PATH`、`DSTJIT_CONFIG`；
  - `vm` 缺省读 `dstjit.json` 的 `lua_vm_type`，再缺省 `jit`；
  - `skip_sign=false`（缺省）时先做 sign+check；失败会 `WARN` 并降级 `puc`，
    与 `dstjit run` 一致；`skip_sign=true` 完全跳过。
  - 任一 shard 启动失败会杀掉本次已启动的子进程并返回 500。
  - **shard 粒度**：新字段 `shards`（按名字数组）优先于旧字段 `shard`。
    `shards` 必须非空、无重复、每个名字都存在，并且**恰好包含一个
    `is_master` shard**；缺 master、多个 master、空数组、未知名字都返回
    400，错误信息带候选 shard。只拉起选中的 shard，响应 `shards` 为本次
    实际启动的 shard 名。
- **停止**：`graceful=true`（缺省）先向目标 shard 发 `SIGTERM`，等待
  `timeout_s`（缺省 10s）后对仍存活的进程发 `SIGKILL`；
  `graceful=false` 直接 `SIGKILL`。
  - `shards` 缺省或空数组 = 停全部；给出子集时只停这些 shard，从 `pids`
    删除对应项，其余 shard 继续运行。
  - `last_exit` 只在本次操作把实例**全部停掉**时写入，记录本次停止的最后
    一个 shard；子集停止不写。
  - 未知 shard 名 → 400；重复 stop 已停的 shard 幂等，返回 200 且
    `shards` 为本次实际停掉的列表（可能为空）。
  - 响应 `shards` 为本次实际 stop 的 shard 名。
- 子进程自行退出时，下一次 `/api/state` 或指标采样会回收它并记录
  `last_exit`；全部退出后实例自动变为 `running=false`。

## 模组

复用 15c 的实现：文件在 `<install>/mods/<id>/`，登记在
`<install>/mods/dedicated_server_mods_setup.lua`，启用状态写各 shard 的
`modoverrides.lua`。

- `GET /api/mods`：列出已下载目录与 `ServerModSetup` 已登记的 id；
  `size_kb` 为目录大小向上取整；`enabled` 为 `shard → bool`。
- `POST /api/mods/add`：解析数字 id 或创意工坊 URL，写入 setup 登记；
  `enable=true` 时把选中 shard（缺省 `all`）的 override 置为启用。
  不下载文件（下载仍走 `dstjit mod add`）；未下载的 mod 以
  `installed=false` 出现在列表里。
- `DELETE /api/mods/{id}`：删除目录并去掉 setup 登记；`purge_overrides=true`
  时同时清理选中 shard 的 `modoverrides.lua`（先备份 `.bak`）。

## 插件接口契约

v1 只有入口，注册表为空，`GET /api/plugins` 返回 `{"plugins":[]}`。
未注册的插件路径由路由 fallback 返回 404。

```rust
pub trait ConsolePlugin: Send + Sync {
    fn name(&self) -> &str;
    fn register(&self, r: &mut Router);
}

pub fn register_plugin(p: Box<dyn ConsolePlugin>);
```

`Router` 是 `axum::Router<AppState>`（`AppState = Arc<ConsoleState>`）。
`register` 收到的是可变引用，插件用 `std::mem::take` 取走、加路由、再放回：

```rust
struct MyPlugin;

impl ConsolePlugin for MyPlugin {
    fn name(&self) -> &str { "my-plugin" }
    fn register(&self, r: &mut Router) {
        *r = std::mem::take(r)
            .route("/api/plugins/my/ping", get(|| async { "pong" }));
    }
}

// 在 serve 启动前：
register_plugin(Box::new(MyPlugin));
```

约定：

1. 插件路由必须挂在 `/api/plugins/<name>/...` 下，避免与核心 API 冲突。
2. `name()` 用于 `/api/plugins` 展示，必须稳定且唯一。
3. v1 的注册表是进程级全局变量；未来若要动态加载，只需在启动前调用
   `register_plugin`，或在 serve 初始化处读取配置后注册。

## 静态托管

- 未传 `--static-dir`：默认托管构建期嵌入 `dstjit` 二进制的 `web/dist`；
  `GET /` 返回内嵌 `index.html`（200 `text/html`）。
- `--static-dir <dist>`：仍可覆盖为磁盘目录；`GET /` 返回 `<dist>/index.html`，
  目录里没有 `index.html` 时返回 **200** `text/plain` 的“前端未构建”，不会 500。
- 未嵌入前端（例如本地干净 checkout 未构建 `web/dist`）且未传 `--static-dir`：
  `GET /` 返回 **200** `text/plain` 的“前端未构建”，不会 500。
- 其他非 `/api/` 路径优先匹配内嵌/磁盘托管根中的文件，按扩展名返回；拒绝 `..`
  与绝对路径，找不到返回 404。`/api/` 下的未知路径始终 404。
- 缓存头：`/` 与 `index.html`（含“前端未构建”文本）一律
  `Cache-Control: no-store` + `Pragma: no-cache`；`/assets/*` 或文件名带
  内容哈希的静态文件用 `public, max-age=31536000, immutable`；其余无哈希
  静态文件用 `public, max-age=300`。JSON API 不加缓存头。

## 依赖与测试

- 新增依赖：`axum 0.8`、`tokio 1`（`rt-multi-thread`/`net`/`signal`/`time`/
  `macros`）。无数据库、无模板引擎。
- 端到端用例 `crates/dstjit-cli/tests/console_api.rs` 用**假可执行文件**
  （忙循环 shell 脚本）验证：初始 stopped → start 后 running/pids →
  重复 start 409 → metrics ≥3 点且 CPU/RSS 为正 → logs → stop 后
  last_exit；mods 三端点；plugins 空表与未知路径 404；静态托管（无
  `--static-dir` 时嵌入前端返回 200 HTML，否则 200 文本“前端未构建”；
  `--static-dir` 覆盖与缓存头）；`--bind 0.0.0.0` 启动 stderr 含 `WARN`。
- 测试通过原始 TCP 发 HTTP/1.1 请求，不引入 HTTP 客户端依赖。

## 17b 会用到什么

前端只需轮询 `/api/state` 与 `/api/metrics`，用
`/api/server/start|stop` 控制实例，用 `/api/mods*` 管理模组。
插件页面通过 `/api/plugins` 判断是否启用。
