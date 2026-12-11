#!/usr/bin/env bash
# Build the PUC Lua 5.1.5 reference shared library used by the Rust and Python
# gates.
#
# Sources: vendor/lua-5.1.5 (official lua.org tarball, fetched by
# tools/fetch-vendor.sh).
# Outputs:
#   artifacts/liblua51ref-gcc9.so
#   artifacts/ref-functions-gcc9.json
#
# The historical artifact name says "gcc9" because the reference should be
# built with the compiler recorded in the target binary. This script prefers
# gcc-9 and falls back to the host C compiler when gcc-9 is not available.
# Set GCC9=/path/to/gcc-9 to force a compiler.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/artifacts"
SRC="${LUA51_SRC:-$ROOT/vendor/lua-5.1.5/src}"

export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

die() { printf '[build-ref] ERROR: %s\n' "$*" >&2; exit 1; }
log() { printf '[build-ref] %s\n' "$*" >&2; }

[ -f "$SRC/lua.h" ] || die "missing $SRC/lua.h (run tools/fetch-vendor.sh first)"

release="$(sed -n 's/^#define LUA_RELEASE[[:space:]]*"\(.*\)"/\1/p' "$SRC/lua.h")"
version="$(sed -n 's/^#define LUA_VERSION[[:space:]]*"\(.*\)"/\1/p' "$SRC/lua.h")"
case "$release" in
  "Lua 5.1.5") ;;
  *) die "unexpected LUA_RELEASE '$release' (want Lua 5.1.5)" ;;
esac
log "LUA_RELEASE = $release"
log "LUA_VERSION = $version"

detect_cc() {
  if [ -n "${GCC9:-}" ]; then
    printf '%s\n' "$GCC9"
  elif command -v gcc-9 >/dev/null 2>&1; then
    command -v gcc-9
  elif [ -x "$ROOT/toolchain/gcc9/usr/bin/gcc-9" ]; then
    printf '%s\n' "$ROOT/toolchain/gcc9/usr/bin/gcc-9"
  elif [ -x "/tmp/gcc9root/usr/bin/gcc-9" ]; then
    printf '%s\n' "/tmp/gcc9root/usr/bin/gcc-9"
  else
    printf '%s\n' "${CC:-cc}"
  fi
}

CC_BIN="$(detect_cc)"
[ -x "$CC_BIN" ] || die "C compiler not executable: $CC_BIN"

# Ubuntu gcc-9 debs unpacked under a prefix (e.g. /tmp/gcc9root) need -B so the
# driver can find cc1, and a library path for its runtime libraries.
CC_ARGS=()
case "$CC_BIN" in
  */usr/bin/gcc-9)
    prefix="${CC_BIN%/usr/bin/gcc-9}"
    for base in "$prefix"/usr/lib/gcc/*/*; do
      if [ -x "$base/cc1" ]; then
        CC_ARGS+=("-B$base")
        break
      fi
    done
    for lib in "$prefix"/usr/lib/*-linux-gnu; do
      if [ -d "$lib" ]; then
        export LD_LIBRARY_PATH="$lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        break
      fi
    done
    ;;
esac

CC_NAME="$(basename "$CC_BIN")"
CC_VER="$("$CC_BIN" "${CC_ARGS[@]}" -dumpfullversion 2>/dev/null || \
          "$CC_BIN" "${CC_ARGS[@]}" -dumpversion 2>/dev/null || echo unknown)"
case "$CC_NAME" in
  gcc-9) CC_TAG="gcc" ;;
  *) CC_TAG="$CC_NAME" ;;
esac
if [ "$CC_NAME" != "gcc-9" ] && [ "$CC_NAME" != "gcc" ]; then
  log "note: gcc-9 not found, using $CC_NAME $CC_VER (reference semantics are unchanged)"
fi
log "compiler = $CC_BIN ($CC_TAG $CC_VER)"

CORE=(lapi lcode ldebug ldo ldump lfunc lgc llex lmem lobject lopcodes
      lparser lstate lstring ltable ltm lundump lvm lzio
      lauxlib lbaselib ldblib liolib lmathlib loslib ltablib lstrlib
      loadlib linit)

OBJ="$ROOT/build/lua51ref-gcc9-obj"
rm -rf "$OBJ"
mkdir -p "$OBJ" "$OUT"

objs=()
for n in "${CORE[@]}"; do
  "$CC_BIN" "${CC_ARGS[@]}" -O2 -g -fPIC -DLUA_USE_LINUX -I"$SRC" \
    -c "$SRC/$n.c" -o "$OBJ/$n.o"
  objs+=("$OBJ/$n.o")
done

# -nostartfiles avoids needing Ubuntu multiarch crti.o on non-Ubuntu hosts;
# it does not change function code or .symtab.
"$CC_BIN" "${CC_ARGS[@]}" -shared -nostartfiles \
  -Wl,-soname,liblua51ref-gcc9.so \
  -o "$OUT/liblua51ref-gcc9.so" "${objs[@]}" -lm -ldl
rm -rf "$OBJ"

if [ ! -x "$ROOT/build/refexport" ]; then
  mkdir -p "$ROOT/build"
  "${CC:-cc}" -O2 -Wall -Wextra -o "$ROOT/build/refexport" "$ROOT/tools/refexport.c"
fi
"$ROOT/build/refexport" "$OUT/liblua51ref-gcc9.so" "$OUT/ref-functions-gcc9.json" \
  --lua-version "Lua 5.1.5" \
  --compiler "$CC_TAG $CC_VER -O2 -g -fPIC -DLUA_USE_LINUX"

readelf -S "$OUT/liblua51ref-gcc9.so" | grep '\.symtab' >/dev/null \
  || die "liblua51ref-gcc9.so is missing .symtab"
nm -D --defined-only "$OUT/liblua51ref-gcc9.so" | grep ' T lua_gettop$' >/dev/null \
  || die "liblua51ref-gcc9.so is missing lua_gettop"

echo "built $OUT/liblua51ref-gcc9.so ($(stat -c%s "$OUT/liblua51ref-gcc9.so") bytes)"
sha256sum "$OUT/liblua51ref-gcc9.so" "$OUT/ref-functions-gcc9.json"
