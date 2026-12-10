#!/usr/bin/env bash
# Compile tools/refexport.c and export ref-functions.json from the reference .so.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRCDIR="$ROOT/vendor/lua-5.1.5"
BUILDDIR="$ROOT/build"
LIB="$ROOT/artifacts/liblua51ref.so"
OUT="$ROOT/artifacts/ref-functions.json"
CC="${CC:-gcc}"

[ -f "$LIB" ] || { echo "missing $LIB; run tools/build-ref.sh first" >&2; exit 1; }

release="$(sed -n 's/^#define LUA_RELEASE[[:space:]]*"\(.*\)"/\1/p' "$SRCDIR/lua.h")"
gccver="$($CC -dumpfullversion)"
compiler="$(basename "$CC") $gccver -O2 -g -fPIC"

mkdir -p "$BUILDDIR"
$CC -O2 -Wall -Wextra -o "$BUILDDIR/refexport" "$ROOT/tools/refexport.c"
"$BUILDDIR/refexport" "$LIB" "$OUT" \
  --lua-version "$release" --compiler "$compiler"
