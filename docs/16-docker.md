# 16 · Docker 镜像（all-in-one 运行时）

`docker/Dockerfile` 构建一个可直接 `docker compose up` 的 **all-in-one 运行时镜像**，包含：

- SteamCMD：`/opt/steamcmd`，包装脚本 `/usr/local/bin/steamcmd`（`exec /opt/steamcmd/steamcmd.sh "$@"`）
- DST 专服：Steam app `343050`，构建期以 `steam` 用户安装到 `/server`
- `dstjit` CLI：release 构建，`/usr/local/bin/dstjit`
- dstjit JIT 发布产物与签名/参考/线索输入：
  `/usr/local/lib/dstjit/release/`（构建期已执行 `dstjit install --dir /server --from /usr/local/lib/dstjit/release --vm jit`）
- Web 控制台前端 dist：`/usr/local/share/dstjit/web`

默认入口是 `dstjit serve`（Web 控制台 / JSON API / MCP）；启动容器后在网页里即可启动/停止 DST 专服。同一镜像也可直接执行 `dstjit doctor`、`dstjit status`、`dstjit steam update` 等 CLI 子命令。

镜像默认使用 `dstjit install --vm jit`（LuaJIT VM）。签名库 `artifacts/signatures_server.json` 现含 107 symbols、engine hotfix（`engine.register_debug_getsize`）与 `engine_slots`（`core.vm.execution_error`）；Docker smoke 断言 `vm: mode=jit`、host 日志出现 `hotfix: installed=1` 且日志出现 `World generated`。

## 构建

```sh
# 推荐：脚本会切到仓库根目录，并传入版本/commit 构建参数
sh docker/build.sh

# 等价手工命令
docker build -t dstjit:local \
  --build-arg DSTJIT_VERSION=0.1.0 \
  --build-arg DSTJIT_GIT_COMMIT="$(git rev-parse --short=12 HEAD)" \
  -f docker/Dockerfile .
```

`docker/build.sh` 支持环境变量：

| 变量 | 默认值 |
|---|---|
| `DSTJIT_IMAGE` | `dstjit:local` |
| `DSTJIT_VERSION` | `crates/dstjit-cli/Cargo.toml`（回退 `Cargo.toml`）的 `version` |
| `DSTJIT_GIT_COMMIT` | `git rev-parse --short=12 HEAD`（失败时 `unknown`） |

脚本不执行 `docker push`，只用于本机构建。

`docker/Dockerfile` 是三阶段构建：

1. `web-builder`（`node:22-bookworm-slim`）：`npm ci`，再 `npm run build`，产物为 `/src/web/dist`。
2. `builder`（`rust:1-bookworm`）：安装 `build-essential`、`git`、`curl`、`xz-utils`、`libmpfr6`、`libmpc3`、`libgmp10`、`libzstd1` 等工具；`tools/fetch-vendor.sh` → `LUA_TARBALL=/src/vendor/downloads/lua-5.1.5.tar.gz bash tools/shortbody/build-ref-gcc9.sh`（固定 Ubuntu 20.04 GCC 9.4 debs）→ `bash tools/build-luajit.sh --with-patches p1a,p4,p6a` → `cargo build --release -p dstjit-cli -p dstjit-host -p dstjit-shim`；把 `dstjit`、`libInjector.so`、`libdstjit_host.so`、`libluajit-p1a-p4-p6a.so`、`liblua51ref-gcc9.so`、本次生成的 `ref-functions-gcc9.json`、`signatures_server.json`、`clues_server.json` 组装到 `/out/`，并在同一层清理临时目录。参考库必须用 `tools/shortbody/build-ref-gcc9.sh` 的固定 Ubuntu 20.04 GCC 9.4 debs 构建，与 DST 二进制的 GCC 9.4 代码生成匹配；否则运行期 `dstjit sign` 失败会降级 puc，导致 JIT 不生效。
3. 运行层（`debian:bookworm-slim`）：安装 SteamCMD 32 位依赖（`lib32gcc-s1`、`lib32stdc++6`、`libc6-i386`）与 DST 64 位依赖（`libstdc++6`、`libcurl3-gnutls`、`ca-certificates`、`curl`、`tar`、`xz-utils`）；安装 SteamCMD、创建 `steam` 用户（uid/gid 1000）、以 `steam` 用户安装 DST 专服并执行 `dstjit install`。

构建期 SteamCMD 对瞬时 `Missing configuration` 错误最多重试 5 次（每次间隔 15 秒）；成功需同时满足退出码 0、专服可执行文件与 `appmanifest_343050.acf` 存在。

构建期不执行 `dstjit sign`；镜像默认设置 `DSTJIT_SKIP_SIGN=1`，运行时直接使用安装期带入的完整 `signatures_server.json`（107 symbols、engine hotfix 与 `engine_slots`）。非 skip 的运行期重签（`dstjit sign` / `run::sign_and_check`）在写出新签名后会从旧签名库合并保留 engine hotfix 与 `engine_slots`，再校验并替换。`dstjit install` 发现签名 build_id 与当前专服二进制不一致时只打印 WARN，不阻断构建。

SteamCMD 包默认固定 SHA256；可通过构建参数覆盖 URL 或哈希（传空 `STEAMCMD_SHA256` 可跳过校验）：

```sh
docker build -t dstjit:local -f docker/Dockerfile . \
  --build-arg STEAMCMD_SHA256=<sha256>
```

架构只支持 `linux/amd64`。

## GHCR 镜像与发布

GitHub Actions 工作流 `.github/workflows/docker.yml` 在以下情况发布 `linux/amd64` 镜像到 GHCR：

- push tag `v*`
- `workflow_dispatch`，输入必填 `tag`（例如 `v0.1.0`）

发布标签为：

- `ghcr.io/wangsyiiz/dst-luajit-rs:<tag>`
- `ghcr.io/wangsyiiz/dst-luajit-rs:latest`

工作流使用 `GITHUB_TOKEN` 登录 GHCR，先执行 `publish`，再执行 `smoke` job：拉取刚推送的镜像，检查 `dstjit --version`、`/server` 内的专服与 `install.json`，启动 `serve` 容器验证 `/api/health` 返回 `"ok":true`、`/` 返回 200 HTML，并执行 DST world smoke，断言 `vm: mode=jit`、host 日志出现 `hotfix: installed=1` 且日志出现 `World generated`。

若仓库/包为私有，需先登录：

```sh
echo "$GHCR_TOKEN" | docker login ghcr.io -u <github-user> --password-stdin
```

公开包可直接 `docker pull ghcr.io/wangsyiiz/dst-luajit-rs:<tag>`。

## 运行（docker compose）

仓库根目录的 `docker-compose.yml` 定义单服务 `dstjit`，默认使用
`ghcr.io/wangsyiiz/dst-luajit-rs:latest`，同时带本地构建定义：

```sh
# 拉取 GHCR 镜像并启动
docker compose pull
docker compose up -d

# 或从当前工作区构建并启动
docker compose up -d --build

# 查看状态/日志
docker compose ps
docker compose logs -f dstjit

# 停止
docker compose down
```

Compose 的构建参数 `DSTJIT_VERSION`（默认 `0.1.0`）与 `DSTJIT_GIT_COMMIT`（默认 `unknown`）可通过同名环境变量覆盖。

Compose 不覆盖镜像默认 `CMD`，容器启动后运行：

```text
dstjit serve --dir /server --lan --mcp --static-dir /usr/local/share/dstjit/web --saves-root /home/steam/.klei/DoNotStarveTogether
```

`--lan` 监听 `0.0.0.0:8087`；`--mcp` 启用内置 MCP。

### 端口

Compose 映射：

| 宿主机:容器 | 协议 | 用途 |
|---|---|---|
| `8087:8087` | tcp | Web 控制台 / JSON API / MCP |
| `10999:10999` | udp | DST master |
| `10998:10998` | udp | DST caves |

镜像 `EXPOSE` 为 `8087/tcp`、`10999/udp`、`10998/udp`。

### 卷

Compose 使用三个命名卷（不单独挂 `/server/mods` 与 `/server/ugc_mods`，它们在 `/server` 卷内）：

| 卷 | 容器路径 | 用途 |
|---|---|---|
| `dstjit-server` | `/server` | 服务端目录：DST 游戏本体、`bin64/`、`steamapps/`、`mods/`、`ugc_mods/`、`serve.sqlite3`、`dev_mods/` 与 JIT 产物 |
| `dstjit-saves` | `/home/steam/.klei` | 存档 / cluster（`DoNotStarveTogether/`） |
| `dstjit-steam` | `/home/steam/.steam` | SteamCMD 缓存 / 凭据 |

首次创建空 `dstjit-server` 卷时，Docker 会从镜像的 `/server` 自动填充已安装的游戏与 `dstjit` 产物。镜像本身**不声明** `/server` 为 `VOLUME`，避免 `docker run image doctor --dir /server` 这类一次性 CLI 用法复制约 4.5GB 文件；Dockerfile 只声明 `/home/steam/.klei` 与 `/home/steam/.steam`。

若改用宿主机 bind mount，目录需让 uid/gid 1000（`steam`）可写。

### 环境变量

镜像内置：

| 变量 | 值 |
|---|---|
| `HOME` | `/home/steam` |
| `DSTJIT_DIR` | `/server` |
| `DSTJIT_STEAMCMD` | `/usr/local/bin/steamcmd` |
| `DSTJIT_REF_JSON` | `/usr/local/lib/dstjit/release/ref-functions-gcc9.json` |
| `DSTJIT_REF_SO` | `/usr/local/lib/dstjit/release/liblua51ref-gcc9.so` |
| `DSTJIT_CLUES` | `/usr/local/lib/dstjit/release/clues_server.json` |
| `DSTJIT_LUAJIT_LIB` | `/server/bin64/lib64/dstjit/libluajit-p1a-p4-p6a.so` |
| `DSTJIT_PUC_LIB` | `/server/bin64/lib64/dstjit/liblua51ref-gcc9.so` |
| `DSTJIT_SKIP_SIGN` | `1` |

`DSTJIT_LUAJIT_LIB` 与 `DSTJIT_PUC_LIB` 用于 host 运行期 dlopen LuaJIT 与 PUC dump 参考库。

镜像默认设置 `DSTJIT_SKIP_SIGN=1`（非空且非 `0`/`false` 时等价于 `--skip-sign`），跳过运行期重签，直接使用安装期带入的完整 `signatures_server.json`（107 symbols、engine hotfix 与 `engine_slots`）。非 skip 时 `dstjit sign` / `run::sign_and_check` 重签会从旧签名库保留 engine hotfix 与 `engine_slots`，避免丢失 engine 段。若更新服务端二进制导致签名失效，host 会自检失败回退 game，需重新构建镜像或更新签名后再用。

## 用同一镜像执行 CLI

`ENTRYPOINT` 是 `/usr/local/bin/dstjit`，后面的参数直接作为 `dstjit` 子命令：

```sh
# 独立容器（使用镜像内已安装的 /server）
docker run --rm ghcr.io/wangsyiiz/dst-luajit-rs:latest doctor --dir /server
docker run --rm ghcr.io/wangsyiiz/dst-luajit-rs:latest status --dir /server

# 复用 compose 的镜像、环境变量与命名卷
docker compose run --rm dstjit doctor --dir /server
docker compose run --rm dstjit status --dir /server

# 更新 DST 专服（需复用持久化卷）
docker compose run --rm dstjit steam update --dir /server --validate
```

如需复用已有命名卷，可用 `docker run --rm -v <compose项目名>_dstjit-server:/server ...`（或直接使用 `docker compose run`）。

## 边界

- 架构仅 `linux/amd64`；不支持 arm64/armv7。
- 镜像包含完整 SteamCMD、DST 专服 343050 与 dstjit 运行环境；存档与运行期数据通过上述卷持久化。
- 构建期只执行 `dstjit install`，不执行 `dstjit sign`；签名由运行期按需处理。
