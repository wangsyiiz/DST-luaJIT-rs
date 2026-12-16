# syntax=docker/dockerfile:1
#
# all-in-one 运行时镜像：
#   - SteamCMD（/opt/steamcmd + /usr/local/bin/steamcmd 包装脚本）
#   - DST 专服（Steam app 343050，安装在 /server）
#   - dstjit CLI（release 构建，/usr/local/bin/dstjit）
#   - JIT 发布产物与签名/参考/线索输入（/usr/local/lib/dstjit/release/）
#   - Web 控制台前端（web-builder 构建后交给 builder 嵌入 dstjit 二进制）
#
# 构建上下文是仓库根目录（见 docker/build.sh 与 docker-compose.yml）。
# 架构：linux/amd64。

FROM node:22-bookworm-slim AS web-builder
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS builder
WORKDIR /src

ARG DSTJIT_VERSION=0.2.0
ARG DSTJIT_GIT_COMMIT=unknown
ENV DSTJIT_VERSION=$DSTJIT_VERSION DSTJIT_GIT_COMMIT=$DSTJIT_GIT_COMMIT

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential binutils git ca-certificates curl gzip mawk \
      xz-utils libmpfr6 libmpc3 libgmp10 libzstd1 \
 && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY artifacts/signatures_server.json ./artifacts/signatures_server.json
COPY artifacts/ref-functions-gcc9.json ./artifacts/ref-functions-gcc9.json
COPY clues_server.json ./clues_server.json
COPY patches ./patches
COPY tools ./tools
# web-builder 的 dist 放在 workspace 的 web/dist，供 build.rs 嵌入 dstjit。
COPY --from=web-builder /src/web/dist/ ./web/dist/

RUN set -eux; \
    bash tools/fetch-vendor.sh; \
    LUA_TARBALL=/src/vendor/downloads/lua-5.1.5.tar.gz bash tools/shortbody/build-ref-gcc9.sh; \
    bash tools/build-luajit.sh --with-patches p1a,p4,p6a; \
    cargo build --release -p dstjit-cli -p dstjit-host -p dstjit-shim; \
    mkdir -p /out/release; \
    cp target/release/dstjit /out/dstjit; \
    cp target/release/libdstjit_shim.so /out/release/libInjector.so; \
    cp target/release/libdstjit_host.so /out/release/libdstjit_host.so; \
    cp artifacts/libluajit-p1a-p4-p6a.so /out/release/libluajit-p1a-p4-p6a.so; \
    cp artifacts/liblua51ref-gcc9.so /out/release/liblua51ref-gcc9.so; \
    cp artifacts/ref-functions-gcc9.json /out/release/ref-functions-gcc9.json; \
    cp artifacts/signatures_server.json /out/release/signatures_server.json; \
    cp clues_server.json /out/release/clues_server.json; \
    chmod 0755 /out/dstjit; \
    rm -rf target vendor build \
      artifacts/libluajit-p1a-p4-p6a.so \
      artifacts/liblua51ref-gcc9.so \
      artifacts/ref-functions-gcc9.json

FROM debian:bookworm-slim

ARG STEAMCMD_URL=https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz
ARG STEAMCMD_SHA256=cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      lib32gcc-s1 lib32stdc++6 libc6-i386 \
      libstdc++6 libcurl3-gnutls \
      ca-certificates curl tar xz-utils git \
 && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /opt/steamcmd \
 && cd /opt/steamcmd \
 && curl -fsSL "$STEAMCMD_URL" -o steamcmd_linux.tar.gz \
 && if [ -n "$STEAMCMD_SHA256" ]; then \
      echo "$STEAMCMD_SHA256  steamcmd_linux.tar.gz" | sha256sum -c -; \
    fi \
 && tar -xzf steamcmd_linux.tar.gz \
 && rm steamcmd_linux.tar.gz \
 && printf '%s\n' \
      '#!/bin/sh' \
      'exec /opt/steamcmd/steamcmd.sh "$@"' \
      > /usr/local/bin/steamcmd \
 && chmod 0755 /usr/local/bin/steamcmd

RUN groupadd --gid 1000 steam \
 && useradd --uid 1000 --gid 1000 --create-home --shell /bin/bash steam \
 && mkdir -p \
      /home/steam/.steam \
      /home/steam/.klei/DoNotStarveTogether \
      /server/ugc_mods \
      /config \
 && chown -R steam:steam /home/steam /server /config /opt/steamcmd

RUN set -eu; \
    ok=0; \
    attempt=1; \
    while [ "$attempt" -le 5 ]; do \
      echo "steamcmd attempt $attempt/5"; \
      if runuser -u steam -- env HOME=/home/steam /usr/local/bin/steamcmd \
          +force_install_dir /server \
          +login anonymous \
          +app_update 343050 validate \
          +quit \
        && test -x /server/bin64/dontstarve_dedicated_server_nullrenderer_x64 \
        && test -f /server/steamapps/appmanifest_343050.acf; then \
        ok=1; \
        break; \
      fi; \
      if [ "$attempt" -lt 5 ]; then \
        echo "steamcmd attempt $attempt/5 failed; retrying in 15s" >&2; \
        sleep 15; \
      else \
        echo "steamcmd attempt $attempt/5 failed" >&2; \
      fi; \
      attempt=$((attempt + 1)); \
    done; \
    if [ "$ok" -ne 1 ]; then \
      echo "steamcmd failed after 5 attempts" >&2; \
      exit 1; \
    fi

COPY --from=builder /out/dstjit /usr/local/bin/dstjit
COPY --from=builder /out/release/ /usr/local/lib/dstjit/release/
COPY docker/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh

RUN chmod 0755 /usr/local/bin/dstjit /usr/local/bin/docker-entrypoint.sh \
 && runuser -u steam -- env HOME=/home/steam /usr/local/bin/dstjit install \
      --dir /server \
      --from /usr/local/lib/dstjit/release \
      --vm jit \
 && test -f /server/bin64/lib64/dstjit/install.json

ENV HOME=/home/steam \
    DSTJIT_DIR=/server \
    DSTJIT_STEAMCMD=/usr/local/bin/steamcmd \
    DSTJIT_REF_JSON=/usr/local/lib/dstjit/release/ref-functions-gcc9.json \
    DSTJIT_REF_SO=/usr/local/lib/dstjit/release/liblua51ref-gcc9.so \
    DSTJIT_CLUES=/usr/local/lib/dstjit/release/clues_server.json \
    DSTJIT_LUAJIT_LIB=/server/bin64/lib64/dstjit/libluajit-p1a-p4-p6a.so \
    DSTJIT_PUC_LIB=/server/bin64/lib64/dstjit/liblua51ref-gcc9.so \
    DSTJIT_SKIP_SIGN=1 \
    DSTJIT_SERVE_LAN=1 \
    DSTJIT_SERVE_GIT=1 \
    DSTJIT_SERVE_MCP=1 \
    DSTJIT_SERVE_SAVES_ROOT=/home/steam/.klei/DoNotStarveTogether

USER steam
WORKDIR /server

EXPOSE 8087/tcp 10999/udp 10998/udp
VOLUME ["/home/steam/.klei", "/home/steam/.steam"]

ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["serve"]
