# 16 · Docker 镜像（CLI 容器）

镜像只提供 `dstjit` CLI 与 steamcmd，用来安装/更新/签名/自检；**不含游戏本体与存档**，
也不负责常驻守护游戏进程。`dstjit run` 面向已有游戏运行依赖的宿主机/专用运行镜像。

## 构建

```sh
# 推荐：脚本会切到仓库根目录，保证 builder 能看到 crates/
sh docker/build.sh

# 等价手工命令
docker build -t dstjit:local -f docker/Dockerfile .
```

`docker/Dockerfile` 是多阶段构建：

- builder：`rust:1-bookworm`，`cargo build --release -p dstjit-cli --bin dstjit`。
- runner：`debian:bookworm-slim` + `lib32gcc-s1 lib32stdc++6 libstdc++6
  ca-certificates curl tar xz-utils`；steamcmd 装到 `/opt/steamcmd` 并软链到
  `/usr/local/bin/steamcmd`。
- 非 root 用户 `steam`（uid/gid 1000），`HOME=/home/steam`。
- 入口 `ENTRYPOINT ["/usr/local/bin/dstjit"]`，默认 `CMD ["--help"]`。
- 只读基线签名：`/usr/local/lib/dstjit/release/signatures_server.json`。

steamcmd 包可钉 SHA256：

```sh
docker build -t dstjit:local -f docker/Dockerfile . \
  --build-arg STEAMCMD_SHA256=<sha256>
```

不传时跳过校验，生产建议固定 digest 与包哈希。

## 运行

```sh
# 安装专服
docker run --rm -v /srv/dst:/server \
  dstjit:local steam install --dir /server

# 更新
docker run --rm -v /srv/dst:/server -v dstjit-steam:/home/steam/.steam \
  dstjit:local steam update --dir /server --validate

# 装 dstjit 产物（release 目录由调用方挂载或另行提供）
docker run --rm -v /srv/dst:/server -v /opt/dstjit/release:/opt/dstjit/release:ro \
  dstjit:local install --dir /server --from /opt/dstjit/release

# 自检
docker run --rm -v /srv/dst:/server dstjit:local doctor --dir /server
docker run --rm -v /srv/dst:/server dstjit:local status --dir /server
```

## 卷与权限

| 卷 | 用途 |
|---|---|
| `/server` | 服务器目录；镜像只写 `bin64/`、`steamapps/`、`mods/` 与 `ugc_mods/` 等约定位置 |
| `/home/steam/.steam` | steam 缓存/凭据 |
| `/config` | `dstjit.json` 模板（只读挂载即可） |

宿主机目录必须让 uid 1000 可写；否则用
`--user $(id -u):$(id -g)`，并把 `HOME` 指向该 uid 可写的目录。镜像不设
`HEALTHCHECK`，也不做 PID 1 守护。

## 边界

- 镜像**不含游戏本体与存档**，也不从镜像内自我更新。
- 镜像不承诺运行游戏；`dstjit run` 需要宿主机/运行镜像具备 DST 的运行依赖。
- 架构只支持 `linux/amd64`。
