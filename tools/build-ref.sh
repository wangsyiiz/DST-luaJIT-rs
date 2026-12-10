#!/usr/bin/env bash
# Build the Lua 5.1.5 reference shared library used as ground truth for
# API-function matching. Sources are vendored copies of the tree named in the
# dispatch: src/lua51original/src (5.1.5 + Klei/DST extensions). See
# vendor/lua-5.1.5/SOURCE_PROVENANCE.txt. No upstream build artifact is used.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRCDIR="$ROOT/vendor/lua-5.1.5"
BUILDDIR="$ROOT/build/lua51ref"
OUT="$ROOT/artifacts/liblua51ref.so"

CC="${CC:-gcc}"
CFLAGS="-O2 -g -fPIC -Wall"
CPPFLAGS="-DLUA_USE_LINUX"

release="$(sed -n 's/^#define LUA_RELEASE[[:space:]]*"\(.*\)"/\1/p' "$SRCDIR/lua.h")"
case "$release" in
  "Lua 5.1"*) ;;
  *) echo "unexpected LUA_RELEASE: '$release'" >&2; exit 1 ;;
esac
echo "LUA_RELEASE = $release"
echo "LUA_VERSION = $(sed -n 's/^#define LUA_VERSION[[:space:]]*"\(.*\)"/\1/p' "$SRCDIR/lua.h")"

CORE_O=(lapi lcode ldebug ldo ldump lfunc lgc llex lmem lobject lopcodes
        lparser lstate lstring ltable ltm lundump lvm lzio)
LIB_O=(lauxlib lbaselib ldblib liolib lmathlib loslib ltablib lstrlib
       loadlib linit)

mkdir -p "$BUILDDIR" "$ROOT/artifacts"
objs=()
for name in "${CORE_O[@]}" "${LIB_O[@]}"; do
  $CC $CPPFLAGS $CFLAGS -I"$SRCDIR" -c "$SRCDIR/$name.c" -o "$BUILDDIR/$name.o"
  objs+=("$BUILDDIR/$name.o")
done

$CC -shared -Wl,-soname,liblua51ref.so -o "$OUT" "${objs[@]}" -lm -ldl

# Sanity: keep .symtab (do not strip) and expose the public API.
readelf -S "$OUT" | grep -q '\.symtab' || { echo "missing .symtab" >&2; exit 1; }
nm -D --defined-only "$OUT" | grep -q ' T lua_gettop$' || { echo "missing lua_gettop" >&2; exit 1; }
echo "built $OUT ($(stat -c%s "$OUT") bytes)"
