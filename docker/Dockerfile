# syntax=docker/dockerfile:1
#
# 构建上下文是仓库根目录（见 docker/build.sh），这样 builder 才能看到 crates/。

FROM rust:1-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY artifacts/signatures_server.json ./artifacts/signatures_server.json
RUN cargo build --release -p dstjit-cli --bin dstjit

FROM debian:bookworm-slim

ARG STEAMCMD_URL=https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz
ARG STEAMCMD_SHA256=""

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      lib32gcc-s1 lib32stdc++6 libstdc++6 ca-certificates curl tar xz-utils \
 && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /opt/steamcmd \
 && cd /opt/steamcmd \
 && curl -fsSL "$STEAMCMD_URL" -o steamcmd_linux.tar.gz \
 && if [ -n "$STEAMCMD_SHA256" ]; then \
      echo "$STEAMCMD_SHA256  steamcmd_linux.tar.gz" | sha256sum -c -; \
    fi \
 && tar -xzf steamcmd_linux.tar.gz \
 && rm steamcmd_linux.tar.gz \
 && ln -sf /opt/steamcmd/steamcmd.sh /usr/local/bin/steamcmd

RUN id -u steam >/dev/null 2>&1 || useradd -m -u 1000 -s /bin/bash steam

COPY --from=builder /src/target/release/dstjit /usr/local/bin/dstjit
COPY artifacts/signatures_server.json /usr/local/lib/dstjit/release/signatures_server.json

ENV HOME=/home/steam
WORKDIR /home/steam
USER steam

VOLUME ["/server", "/home/steam/.steam", "/config"]

ENTRYPOINT ["/usr/local/bin/dstjit"]
CMD ["--help"]
