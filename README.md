# DST-luaJIT-rs

面向 Don't Starve Together Linux x64 专服（Steam app 343050）的 LuaJIT 加速与运维工具，内置 Web 控制台、MCP 接口与模组开发环境。

QQ 群：1140588976

## JIT 性能

- 默认 LuaJIT，可切换原生 PUC：`dstjit run --vm jit|puc`、`dstjit install --vm jit|puc`，或在 Web 控制台启停面板/设置页切换。
- 异常时自动回退原生 PUC，不阻断起服。
- 600 s 空载 tick 耗时对比（口径：600 s、master-only、无玩家、离线存档、scheduler tick 耗时，不等于整帧）：

| 指标 | puc | jit | 变化 |
|---|---:|---:|---:|
| avg (ms) | 0.306 | 0.188 | −38.6% |
| p50 (ms) | 0.224 | 0.119 | −46.9% |
| p95 (ms) | 0.573 | 0.350 | −38.9% |
| p99 (ms) | 1.047 | 0.668 | −36.2% |
| tick 数 | 17926 | 17944 | — |

有玩家、mod 或多 shard 时负载会变化，以上空载数据不能直接外推。

## Web 控制台

- 启动：`dstjit serve --dir <server>`，打开 `http://127.0.0.1:8087/`；前端已嵌入二进制，无需单独构建或部署。`--lan` 允许局域网访问，`--static-dir <dir>` 可用磁盘前端覆盖内嵌版本。
- 无内置登录鉴权，对外暴露前请做好网络隔离或反向代理鉴权。
- 功能：
  - 启停 master/caves 与状态、内存查看
  - CPU/RSS 与 tick 监控曲线、日志查看
  - 存档管理：列表、上传、应用、配置、批量更新
  - 模组管理：搜索、下载、更新、启用
  - 定时任务、玩家管理（列表/给物品/踢人）
  - doctor、设置、API Token

## MCP

- 跟随 `dstjit serve`：`dstjit serve --mcp` 开启（CLI 默认关闭；Docker 默认开启）。
- 提供 Streamable HTTP `/mcp` 端点，24 个工具覆盖状态、指标、日志、启停、控制台、玩家、模组、存档、配置、定时任务与模组开发。
- 危险写操作需显式传 `confirm: true`。

## 模组开发

- CLI `dstjit dev`：用模板创建和管理工程，一键应用到服务器；开发工程与 `mods/` 隔离，应用后才写入服务器。
- Web「模组开发」：工程列表与向导创建，在新标签页打开编辑器（Lua 高亮、多文件标签、文件树、搜索、minimap 等）。
- 内置 Git 托管与 API Token 鉴权，支持全局/项目 Git 配置。
- 语法补全（LSP）尚未接入。

## 安装

### A. Docker Compose（推荐，all-in-one）

前置：Docker + Compose v2，`linux/amd64`。

镜像：`ghcr.io/wangsyiiz/dst-luajit-rs:latest` / `:<tag>`，由 `.github/workflows/docker.yml` 在推送 tag `v*` 或手动 `workflow_dispatch` 时构建推送（`linux/amd64`）。GHCR 镜像可直接拉取，也可从本地源码构建：`docker compose up -d --build`。镜像包含 SteamCMD、DST 343050、dstjit CLI、JIT 产物与已嵌入前端的二进制，构建期已执行 `dstjit install --vm jit`。

仓库根目录的 `docker-compose.yml`：

```yaml
services:
  dstjit:
    image: ghcr.io/wangsyiiz/dst-luajit-rs:latest
    build:
      context: .
      dockerfile: docker/Dockerfile
      args:
        DSTJIT_VERSION: ${DSTJIT_VERSION:-0.2.0}
        DSTJIT_GIT_COMMIT: ${DSTJIT_GIT_COMMIT:-unknown}
    restart: unless-stopped
    init: true
    stop_grace_period: 30s
    environment:
      DSTJIT_SERVE_LAN: ${DSTJIT_SERVE_LAN:-1}
      DSTJIT_SERVE_GIT: ${DSTJIT_SERVE_GIT:-1}
      DSTJIT_SERVE_MCP: ${DSTJIT_SERVE_MCP:-1}
      DSTJIT_SERVE_BIND: ${DSTJIT_SERVE_BIND:-}
      DSTJIT_SERVE_STATIC_DIR: ${DSTJIT_SERVE_STATIC_DIR:-}
      DSTJIT_SERVE_SAVES_ROOT: ${DSTJIT_SERVE_SAVES_ROOT:-/home/steam/.klei/DoNotStarveTogether}
      DSTJIT_SERVE_ADVERTISE_IP: ${DSTJIT_SERVE_ADVERTISE_IP:-}
    ports:
      - "8087:8087/tcp"
      - "10999:10999/udp"
      - "10998:10998/udp"
    volumes:
      - dstjit-server:/server
      - dstjit-saves:/home/steam/.klei
      - dstjit-steam:/home/steam/.steam

volumes:
  dstjit-server:
  dstjit-saves:
  dstjit-steam:
```

```sh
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

- Web 控制台：`http://<宿主机>:8087/`；MCP：`http://<宿主机>:8087/mcp`

端口：

- `8087/tcp`：控制台 / JSON API / MCP；`10999/udp`：master；`10998/udp`：caves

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
| `DSTJIT_SERVE_STATIC_DIR` | 空 | 可选，`--static-dir` 覆盖内嵌前端 |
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

### B. 本机安装（CLI）

前置：Linux x64；SteamCMD（`/usr/local/bin/steamcmd`，或通过 `DSTJIT_STEAMCMD` / `--steamcmd` 指定；也会在 `PATH` 与常见位置查找）；不要求 Java。Node 22 仅在从源码构建 Web 前端时需要。

#### 1. 获取 `dstjit`

从 GitHub Releases（如 `v0.2.0`）下载 `dstjit-cli-linux-x64.zip`：

```sh
gh release download v0.2.0 -R wangsyiiz/DST-luaJIT-rs -p dstjit-cli-linux-x64.zip
unzip -o dstjit-cli-linux-x64.zip dstjit
sudo install -m 0755 dstjit /usr/local/bin/dstjit
```

JIT 发布包是 `dstjit-jit-linux-x64.zip`，包含 `libInjector.so`、`libdstjit_host.so`、`libluajit-p1a-p4-p6a.so`、`liblua51ref-gcc9.so`、`signatures_server.json` 与 `VERSION`；release 同时提供 `SHA256SUMS` 用于校验。离线安装时可先解压到目录：

```sh
gh release download v0.2.0 -R wangsyiiz/DST-luaJIT-rs -p dstjit-jit-linux-x64.zip
unzip -o dstjit-jit-linux-x64.zip -d /tmp/dstjit-release
```

也可从源码构建（需要先准备 vendor 源码与 GCC 9.4 参考库）：

```sh
bash tools/fetch-vendor.sh
bash tools/build-luajit.sh --with-patches p1a,p4,p6a
LUA_TARBALL=vendor/downloads/lua-5.1.5.tar.gz bash tools/shortbody/build-ref-gcc9.sh
cd web && npm ci && npm run build   # 先构建前端，供嵌入二进制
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
- 省略 `--from` 时使用 `~/.dstjit/dstjit-jit-linux-x64.zip` 缓存；缓存不存在则从 GitHub latest release 下载（`--refresh` 忽略缓存，`--tag` 指定 release）。
- `--vm puc` 写入原生默认；默认写入 `jit`。

#### 4. 自检并启动

```sh
dstjit doctor --dir /server
dstjit status --dir /server
dstjit run --dir /server            # 前台按 shard 起服（--cluster/--shard 可选）
```

或只起 Web 控制台（前端已嵌入二进制，无需单独构建）：

```sh
dstjit serve --dir /server --saves-root ~/.klei/DoNotStarveTogether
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
