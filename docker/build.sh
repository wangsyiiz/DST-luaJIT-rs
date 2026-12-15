#!/bin/sh
set -eu

# 构建上下文必须是仓库根目录：web-builder 需要 web/，builder 需要 crates/ 与 Cargo.lock。
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

IMAGE="${DSTJIT_IMAGE:-dstjit:local}"
VERSION="${DSTJIT_VERSION:-}"
if [ -z "$VERSION" ]; then
  VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/dstjit-cli/Cargo.toml | head -n1)
fi
if [ -z "$VERSION" ]; then
  VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
fi
if [ -z "$VERSION" ]; then
  echo "docker/build.sh: cannot determine DSTJIT_VERSION" >&2
  exit 1
fi

COMMIT="${DSTJIT_GIT_COMMIT:-}"
if [ -z "$COMMIT" ]; then
  COMMIT=$(git rev-parse --short=12 HEAD 2>/dev/null || true)
fi
if [ -z "$COMMIT" ]; then
  COMMIT=unknown
fi

exec docker build \
  -t "$IMAGE" \
  --build-arg "DSTJIT_VERSION=$VERSION" \
  --build-arg "DSTJIT_GIT_COMMIT=$COMMIT" \
  -f docker/Dockerfile \
  .
