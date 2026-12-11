#!/bin/sh
set -eu

# 构建上下文必须是仓库根目录：builder 需要 crates/ 与 Cargo.lock。
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

exec docker build -t dstjit:local -f docker/Dockerfile .
