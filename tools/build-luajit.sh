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
# Source tarball is the coordinator-provided /tmp/luajit-v2.1.tar.gz.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARBALL="${LUAJIT_TARBALL:-/tmp/luajit-v2.1.tar.gz}"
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

[ -s "$TARBALL" ] || { echo "missing $TARBALL" >&2; exit 1; }
[ "$(stat -c%s "$TARBALL")" = "1103579" ] || { echo "unexpected tarball size" >&2; exit 1; }
echo "9d01c03b8af338080f7200239e7fa4d42a69a92c16c78e8d10b3fdbe856a622e  $TARBALL" \
  | sha256sum -c - >/dev/null

# Always keep vendor/luajit-2.1 pristine.
rm -rf "$CLEAN"
mkdir -p "$CLEAN"
tar -xzf "$TARBALL" -C "$CLEAN" --strip-components=1

SRC="$CLEAN"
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
  cp -a "$CLEAN" "$SRC"
  for pf in "${PATCHFILES[@]}"; do
    ( cd "$SRC" && git apply "$pf" )
  done
fi

make -C "$SRC/src" clean >/dev/null 2>&1 || true
# CCDEBUG=-g and TARGET_STRIP=@: keep .symtab/.debug_info: upstream's Makefile
# otherwise runs strip on the shared library.
make -C "$SRC/src" BUILDMODE=shared -j"$(nproc)" \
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

readelf -S "$OUT" | grep -q '\.symtab'
echo "built $OUT ($VER${PATCHES:+, patches=$PATCHES})"
if [ -z "$PATCHES" ]; then
  sha256sum "$OUT" "$ROOT/artifacts/luajit-functions.json"
else
  sha256sum "$OUT"
fi

if [ -n "$PATCHES" ]; then
  rm -rf "$SRC"
fi
