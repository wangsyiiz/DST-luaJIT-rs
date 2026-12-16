# DST-luaJIT-rs

面向 Don't Starve Together Linux x64 专服（Steam app 343050）的 LuaJIT 注入方案：用 Rust 复刻 `DontStarveLuaJIT2` 主干，在 API 级接管 Lua 运行时，目标是让专服更快、且服务端 mod 可用。

默认 VM 为 LuaJIT（官方 v2.1 + `p1a`/`p4`/`p6a` 补丁），保留原生 PUC（`puc`）模式；host 自检失败会自动降级。本项目不是完整 Rust 服务端，不做业务插件。

## JIT 性能

- 默认 VM 是 LuaJIT（`libluajit-p1a-p4-p6a.so`），可切换原生 PUC：
  - `dstjit run --vm jit|puc`、`dstjit install --vm jit|puc`；
  - Web 控制台启停面板/设置页写入 `dstjit.json`（`dstjit serve` 本身没有 `--vm` 选项）；
  - 直接改 `dstjit.json` 的 `LuaVmType`/`lua_vm_type`（`jit`/`game`；CLI 的 `puc` 对应 `game`）；
  - 环境变量 `DSTJIT_LUA_VM=jit|puc` 覆盖（host 启动期读取一次）。
- 签名与校验：起服前会对当前专服二进制重签并校验（签名库 107 symbols、engine hotfix `engine.register_debug_getsize`、1 个 `engine_slot` `core.vm.execution_error`）。校验或 host 自检失败时自动降级为原生 PUC，不阻断起服。`--skip-sign` / `DSTJIT_SKIP_SIGN` 仅供调试；Docker 镜像默认 `DSTJIT_SKIP_SIGN=1`，直接使用安装期完整签名（见 [docs/16-docker.md](docs/16-docker.md)）。
- tick 耗时对比（[docs/27-tick-probe.md](docs/27-tick-probe.md)；口径：600 s、master-only、无玩家、离线存档、scheduler tick 耗时，不等于整帧）：

| 指标 | puc | jit | 变化 |
|---|---:|---:|---:|
| avg (ms) | 0.306 | 0.188 | −38.6% |
| p50 (ms) | 0.224 | 0.119 | −46.9% |
| p95 (ms) | 0.573 | 0.350 | −38.9% |
| p99 (ms) | 1.047 | 0.668 | −36.2% |
| tick 数 | 17926 | 17944 | — |

全新世界可正常生成到 `World generated`。以上为空载基准；有玩家、mod 或多 shard 时负载会变化，不能直接外推。

## Web 控制台

- 启动：`dstjit serve --dir <server>`，默认监听 `127.0.0.1:8087`；无内置登录鉴权，对外暴露前请做好网络隔离或反向代理鉴权。
- 监听：`--lan` 改为 `0.0.0.0`（端口沿用 `--bind` 或默认 8087）；`--bind <ip:port>` 指定地址。
- 前端静态目录：`--static-dir <web/dist>`（先执行 `cd web && npm ci && npm run build`；Docker 镜像已内置 `/usr/local/share/dstjit/web`）。
- 存档根：`--saves-root`，默认 `~/.klei/DoNotStarveTogether`。
- 主要页面与能力：
  - 监控与启停控制台：按 shard 的 CPU/RSS 采样曲线、tick p50/p95/p99 探针（`--tick-probe`）与日志；按 shard 启停（master 运行中可追加其他 shard）、查看内存与状态、一键启动全部世界与整实例停止。
  - 存档管理：`Cluster_*` 列表、搜索、按修改时间排序、zip 上传解压、应用、集群/shard 配置表单；存档模组配置项、启用开关、批量下载与更新队列。
  - 模组管理：新增 modid/创意工坊 URL、列表搜索、下载、删除、批量下载/更新队列（后台调用 `dstjit mod add|update`）。
  - 其他：定时任务（cron）、玩家列表/给物品/踢人、doctor 重新检测、设置（`dstjit.json` 表单含 VM/模组队列/路径等、全局 Git 配置、API Token）。
- 持久化：serve 的 API Token、cron、模组队列、图标缓存、全局 Git 配置与当前存档都在 `<dir>/bin64/lib64/dstjit/serve.sqlite3`；`dstjit.json` 仍存放主机/CLI 配置。

## MCP

- 跟随 `dstjit serve`：`dstjit serve --mcp` 开启（CLI 默认关闭；Docker 镜像默认开启）。
- 端点：Streamable HTTP `http://<host>:8087/mcp`，POST JSON-RPC；GET 返回 405（不支持 server-initiated SSE stream）；DELETE 返回 204 关闭会话。
- 24 个工具：

```text
dst_status, dst_metrics, dst_diagnose, dst_logs, dst_items
dst_server_start, dst_server_stop, dst_console_exec
dst_players_list, dst_player_action
dst_mods_list, dst_mods_search, dst_mod_install, dst_mod_remove, dst_mod_queue, dst_mod_check_updates
dst_saves_list, dst_save_apply, dst_save_config, dst_config, dst_schedules
dst_dev_projects, dst_dev_files, dst_dev_apply
```

- 危险写操作（停止专服、控制台执行、玩家操作、模组安装/删除/队列变更、存档应用/配置、配置写入、定时任务变更、开发工程写入/同步等）需显式传 `confirm: true`。

## 模组开发

- CLI `dstjit dev`：工程位于 `<server>/dev_mods/<folder>/`，与 `mods/` 隔离，不参与 `dstjit mod list`；只有 `dev apply` 才同步到 `mods/<folder>/`，给出 `--cluster` 时合并写入 `modoverrides.lua`。
  - 子命令：`new`、`templates`、`add`、`mkdir`、`update`、`list`、`apply`、`files`、`read`、`write`。
  - `new` 模板：`blank`、`prefab`、`hook`、`recipe`、`worldgen`、`ui`、`server`、`character`；`add` 可追加 `prefab`、`component`、`widget`、`character`、`worldgen`、`recipe`、`hook`、`server`。
  - `new` 默认 `git init` 建立 `main` 分支并做初始提交；`--no-git` 可关闭；支持 `--git-name` / `--git-email` 写入工程级身份。
- Web「模组开发」（`#/dev`）：工程网格列表、3 步创建向导（模板 → 模组信息 → Git 配置）、卡片编辑信息/Git 设置；点击卡片在新的浏览器 tab 打开编辑器（`#/dev/project/<folder>`）。
  - 编辑器：CodeMirror 6 + Lua 高亮、多文件 tab、minimap、文件树右键新建文件/新建文件夹、文件名搜索下拉、返回控制台。
  - 如实说明：编辑器 LSP 目前只接了前端 `@codemirror/lsp-client`，后端语言服务器尚未实现；不提供动画编辑器，仅用 `steam://` 链接跳转官方模组工具。
- Git：内建 `git-http-backend` 在 `/git/<path>` 暴露仓库（默认开启；`dstjit serve --no-git` 后 `/git/*` 返回 404）。API Token 在设置页生成（`/api/tokens`，明文只显示一次），用于 `/git` 的 Basic `user:token` 或 Bearer 鉴权；全局 Git 配置与工程级 `user.name`/`user.email` 可在 Web 设置/工程卡片配置。

## 安装

### A. Docker Compose（推荐，all-in-one）

前置：Docker + Compose v2，`linux/amd64`。

镜像：`ghcr.io/wangsyiiz/dst-luajit-rs:latest` / `:<tag>`，由 `.github/workflows/docker.yml` 在推送 tag `v*` 或手动 `workflow_dispatch` 时构建推送（`linux/amd64`）。镜像包当前为私有，拉取前需 `docker login ghcr.io`（具有 `read:packages` 权限的 token）；也可从本地源码构建：`docker compose up -d --build`。镜像包含 SteamCMD、DST 343050、dstjit CLI、JIT 产物与 Web 前端，构建期已执行 `dstjit install --vm jit`。

```sh
docker login ghcr.io
docker compose pull
docker compose up -d
docker compose ps
docker compose logs -f dstjit
```

或本地构建启动：

```sh
docker compose up -d --build
```

访问：

- Web 控制台：`http://<宿主机>:8087/`
- MCP：`http://<宿主机>:8087/mcp`

端口：

- `8087/tcp`：控制台 / JSON API / MCP
- `10999/udp`：master
- `10998/udp`：caves

卷：

| 卷 | 容器路径 | 用途 |
|---|---|---|
| `dstjit-server` | `/server` | 首次自动从镜像填充 DST + dstjit 安装文件 |
| `dstjit-saves` | `/home/steam/.klei` | 存档 |
| `dstjit-steam` | `/home/steam/.steam` | Steam 缓存/凭据 |

环境变量（`docker-compose.yml` / `docker-entrypoint.sh`）：

| 变量 | 默认值 | 说明 |
|---|---|---|
| `DSTJIT_SERVE_LAN` | `1` | 加 `--lan`，监听 `0.0.0.0`；设 `0` 关闭 |
| `DSTJIT_SERVE_GIT` | `1` | 开启 `/git/*`；设 `0` 追加 `--no-git` |
| `DSTJIT_SERVE_MCP` | `1` | 开启 `/mcp`；设 `0` 关闭 |
| `DSTJIT_SERVE_BIND` | 空 | 非空时 `--bind <addr>`；注意 `DSTJIT_SERVE_LAN=1` 会把 host 覆盖为 `0.0.0.0`，要绑 `127.0.0.1` 自定义端口须同时设 `LAN=0` |
| `DSTJIT_SERVE_STATIC_DIR` | `/usr/local/share/dstjit/web` | `--static-dir` |
| `DSTJIT_SERVE_SAVES_ROOT` | `/home/steam/.klei/DoNotStarveTogether` | `--saves-root` |
| `DSTJIT_SERVE_ADVERTISE_IP` | 空 | 非空时 `--advertise-ip <ip>` |

布尔变量接受 `1/true/yes/on`、`0/false/no/off`（大小写与首尾空白忽略），非法值退出 `2`。

覆盖示例：

```sh
DSTJIT_SERVE_MCP=0 DSTJIT_SERVE_GIT=0 docker compose up -d
DSTJIT_SERVE_LAN=0 DSTJIT_SERVE_BIND=127.0.0.1:9000 docker compose up -d
```

也可写入仓库根目录的 `.env`。

显式参数优先：`docker compose run --rm dstjit doctor --dir /server`、`docker compose run --rm dstjit status --dir /server` 等非 `serve` 子命令，或带额外参数的 `serve ...`，会原样透传，不再读取 `DSTJIT_SERVE_*`。默认 `CMD ["serve"]`；参数为空或只有单个 `serve` 时，entrypoint 固定 `--dir /server` 并按 `DSTJIT_SERVE_*` 组装参数（显式带额外 `serve` 参数时请自带 `--dir /server`）。

升级：拉取/重建新镜像后重启容器（`docker compose pull && docker compose up -d`）；数据保留在命名卷中，`docker compose down` 不删卷，`docker compose down -v` 会删卷。

镜像默认环境还包含 `DSTJIT_SKIP_SIGN=1`、`DSTJIT_LUAJIT_LIB` 等，见 [docs/16-docker.md](docs/16-docker.md)。

### B. 本机安装（CLI）

前置：Linux x64；SteamCMD（`/usr/local/bin/steamcmd`，或通过 `DSTJIT_STEAMCMD` / `--steamcmd` 指定；也会在 `PATH` 与常见位置查找）；不要求 Java。Node 22 仅在从源码构建 Web 前端时需要。

#### 1. 获取 `dstjit`

从 GitHub Releases（如 `v0.1.0`）下载 `dstjit-cli-linux-x64.zip`（私有仓库需带上 `GITHUB_TOKEN` 或先登录 `gh`）：

```sh
gh release download v0.1.0 -R wangsyiiz/DST-luaJIT-rs -p dstjit-cli-linux-x64.zip
unzip -o dstjit-cli-linux-x64.zip dstjit
sudo install -m 0755 dstjit /usr/local/bin/dstjit
```

JIT 发布包是 `dstjit-jit-linux-x64.zip`，包含 `libInjector.so`、`libdstjit_host.so`、`libluajit-p1a-p4-p6a.so`、`liblua51ref-gcc9.so`、`signatures_server.json` 与 `VERSION`；release 同时提供 `SHA256SUMS` 用于校验。离线安装时可先解压到目录：

```sh
gh release download v0.1.0 -R wangsyiiz/DST-luaJIT-rs -p dstjit-jit-linux-x64.zip
unzip -o dstjit-jit-linux-x64.zip -d /tmp/dstjit-release
```

也可从源码构建（需要先准备 vendor 源码与 GCC 9.4 参考库）：

```sh
bash tools/fetch-vendor.sh
bash tools/build-luajit.sh --with-patches p1a,p4,p6a
LUA_TARBALL=vendor/downloads/lua-5.1.5.tar.gz bash tools/shortbody/build-ref-gcc9.sh
cargo build --release --workspace
```

#### 2. 安装 DST 专服

```sh
dstjit steam install --dir /server
# 已有则更新：
dstjit steam update --dir /server
```

默认使用 Steam app `343050`、`public` 分支、`anonymous` 登录。

#### 3. 把 dstjit 安装到服务器目录

```sh
dstjit install --dir /server --vm jit
```

- `--from <release-dir>` 可指定离线发布目录（含 `libInjector.so`、`libdstjit_host.so`、`libluajit-*.so`、`signatures_server.json`；如解压出的 `/tmp/dstjit-release`）。
- 省略 `--from` 时使用 `~/.dstjit/dstjit-jit-linux-x64.zip` 缓存；缓存不存在则从 GitHub latest release 下载（私有仓库需设置 `GITHUB_TOKEN` / `GH_TOKEN` / `DSTJIT_GITHUB_TOKEN`；`--refresh` 忽略缓存，`--tag` 指定 release）。
- `--vm puc` 写入原生默认；默认写入 `jit`。

#### 4. 自检并启动

```sh
dstjit doctor --dir /server
dstjit status --dir /server
dstjit run --dir /server            # 前台按 shard 起服（--cluster/--shard 可选）
```

或只起 Web 控制台：

```sh
cd web && npm ci && npm run build   # 生成 web/dist（Docker 镜像已内置）
dstjit serve --dir /server --static-dir web/dist --saves-root ~/.klei/DoNotStarveTogether
# 对外/局域网加 --lan；需要 MCP 加 --mcp；Git HTTP 默认开，不需要时加 --no-git
```

#### 5. 更新

```sh
dstjit update --check                # 查当前/最新版本
dstjit update                        # 更新 CLI 自身
dstjit update --jit --dir /server    # 同时更新 JIT so 并应用到服务器目录
```

DST 专服本体更新使用 `dstjit steam update --dir /server`。

可选卸载（恢复原专服入口并删除 dstjit 安装目录）：

```sh
dstjit uninstall --dir /server
```

## 文档索引

- [docs/16-docker.md](docs/16-docker.md)：Docker 镜像 / Compose 契约
- [docs/27-tick-probe.md](docs/27-tick-probe.md)：tick 性能基准
- [docs/12-cli-and-image.md](docs/12-cli-and-image.md)：CLI 契约
- [docs/14-perf-ab.md](docs/14-perf-ab.md)：`game` vs `jit` CPU A/B
- [docs/19-console-backend.md](docs/19-console-backend.md)：Web 控制台后端
- [docs/22-console-frontend.md](docs/22-console-frontend.md)：Web 控制台前端
- [web/README.md](web/README.md)：前端开发说明
