#!/usr/bin/env bash
# Build official LuaJIT v2.1 with full symbols.
#
#   tools/build-luajit.sh                     -> artifacts/libluajit.so
#   tools/build-luajit.sh --with-patches p3   -> artifacts/libluajit-p3.so
#   tools/build-luajit.sh --with-patches p1a  -> artifacts/libluajit-p1a.so
#   tools/build-luajit.sh --with-patches p1a,p4 -> artifacts/libluajit-p1a-p4.so
#
# --with-patches takes a fixed, comma-separated, left-to-right patch list.
#
# Source tarball is the pinned commit archive fetched by tools/fetch-vendor.sh.
# Override with DSTJIT_LUAJIT_TARBALL (also used by --offline).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LUAJIT_COMMIT="b82d612fe6d4d9901e63cb9fb9d7ddd201b03180"
LUAJIT_SHA256="f3d3ac2702e8fac5e7db30d8ac8092e5180113f769d6f5ae0ac88d1f79c2ae9e"
TARBALL="${DSTJIT_LUAJIT_TARBALL:-${LUAJIT_TARBALL:-$ROOT/vendor/downloads/luajit-$LUAJIT_COMMIT.tar.gz}}"
JOBS="${DSTJIT_JOBS:-$(nproc 2>/dev/null || echo 1)}"
CLEAN="$ROOT/vendor/luajit-2.1"
PATCHES=""

while [ $# -gt 0 ]; do
  case "$1" in
    --with-patches)
      [ $# -ge 2 ] || { echo "--with-patches needs a value" >&2; exit 2; }
      PATCHES="$2"; shift 2 ;;
    *)
      echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

# Prefer the tree already extracted by tools/fetch-vendor.sh; fall back to the
# pinned tarball if only that is available.
if [ -f "$CLEAN/src/luajit_rolling.h" ]; then
  BASE="$CLEAN"
else
  [ -s "$TARBALL" ] || {
    echo "missing $TARBALL (run tools/fetch-vendor.sh, or set DSTJIT_LUAJIT_TARBALL)" >&2
    exit 1
  }
  actual="$(sha256sum "$TARBALL" | awk '{print $1}')"
  if [ "$actual" != "$LUAJIT_SHA256" ]; then
    echo "LuaJIT tarball sha256 mismatch" >&2
    echo "  文件:        $TARBALL" >&2
    echo "  期望 sha256: $LUAJIT_SHA256" >&2
    echo "  实际 sha256: $actual" >&2
    exit 1
  fi
  rm -rf "$CLEAN"
  mkdir -p "$CLEAN"
  tar -xzf "$TARBALL" -C "$CLEAN" --strip-components=1
  BASE="$CLEAN"
fi

TAG=""
if [ -n "$PATCHES" ]; then
  IFS=',' read -r -a PATCH_NAMES <<< "$PATCHES"
  PATCHFILES=()
  for pn in "${PATCH_NAMES[@]}"; do
    case "$pn" in
      p1a) PATCHFILES+=("$ROOT/patches/p1a-puc-dump-bridge.patch") ;;
      p3)  PATCHFILES+=("$ROOT/patches/p3-reject-lj-bytecode.patch") ;;
      p4)  PATCHFILES+=("$ROOT/patches/p4-raise-upvalue-limit.patch") ;;
      *)   echo "unsupported patch: $pn" >&2; exit 2 ;;
    esac
  done
  [ "${#PATCHFILES[@]}" -gt 0 ] || { echo "empty patch set" >&2; exit 2; }
  TAG="${PATCHES//,/-}"
  SRC="$ROOT/build/luajit-$TAG-src"
  rm -rf "$SRC"
  cp -a "$BASE" "$SRC"
  for pf in "${PATCHFILES[@]}"; do
    ( cd "$SRC" && git apply "$pf" )
  done
else
  SRC="$ROOT/build/luajit-base-src"
  rm -rf "$SRC"
  cp -a "$BASE" "$SRC"
fi

make -C "$SRC/src" clean >/dev/null 2>&1 || true
# CCDEBUG=-g and TARGET_STRIP=@: keep .symtab/.debug_info: upstream's Makefile
# otherwise runs strip on the shared library.
make -C "$SRC/src" BUILDMODE=shared -j"$JOBS" \
  CFLAGS="-O2 -g -fPIC" CCDEBUG=-g TARGET_STRIP=@:

mkdir -p "$ROOT/artifacts"
if [ -n "$PATCHES" ]; then
  OUT="$ROOT/artifacts/libluajit-$TAG.so"
else
  OUT="$ROOT/artifacts/libluajit.so"
fi
cp -a "$SRC/src/libluajit.so" "$OUT"

VER="$(sed -n 's/^#define LUAJIT_VERSION[[:space:]]*"\(.*\)"/\1/p' "$SRC/src/luajit.h")"

if [ -z "$PATCHES" ]; then
  if [ ! -x "$ROOT/build/refexport" ]; then
    mkdir -p "$ROOT/build"
    cc -O2 -Wall -Wextra -o "$ROOT/build/refexport" "$ROOT/tools/refexport.c"
  fi
  "$ROOT/build/refexport" "$OUT" "$ROOT/artifacts/luajit-functions.json" \
    --lua-version "$VER" --compiler "gcc 16.2.1 -O2 -g -fPIC"
fi

readelf -S "$OUT" | grep '\.symtab' >/dev/null
echo "built $OUT ($VER${PATCHES:+, patches=$PATCHES})"
if [ -z "$PATCHES" ]; then
  sha256sum "$OUT" "$ROOT/artifacts/luajit-functions.json"
else
  sha256sum "$OUT"
fi

rm -rf "$SRC"
