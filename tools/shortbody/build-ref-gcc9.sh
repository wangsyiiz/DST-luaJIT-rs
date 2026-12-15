#!/usr/bin/env bash
# Build the single official reference module:
#   official lua.org 5.1.5 tarball + Ubuntu 20.04 GCC 9.4.0
# (the compiler recorded in the target binary's .comment).
#
# Outputs:
#   artifacts/liblua51ref-gcc9.so
#   artifacts/ref-functions-gcc9.json
#
# Requires network access to archive.ubuntu.com for the compiler packages.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="$ROOT/artifacts"
DEBS="/tmp/gcc9debs"
TOOL="/tmp/gcc9root"
TARBALL="${LUA_TARBALL:-/tmp/lua-5.1.5.tar.gz}"

export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

[ -s "$TARBALL" ] || { echo "missing $TARBALL" >&2; exit 1; }
echo "2e115fe26e435e33b0d5c022e4490567  $TARBALL" | md5sum -c - >/dev/null
echo "2640fc56a795f29d28ef15e13c34a47e223960b0240e8cb0a82d9b0738695333  $TARBALL" | sha256sum -c - >/dev/null

# Replace any previous source tree with the official tarball contents.
rm -rf "$ROOT/vendor/lua-5.1.5"
tar -xzf "$TARBALL" -C "$ROOT/vendor"
SRC="$ROOT/vendor/lua-5.1.5/src"

mkdir -p "$DEBS" "$TOOL" "$OUT"

# package:url:sha256
PACKAGES=(
  "gcc-9_9.4.0-1ubuntu1~20.04.2_amd64.deb:http://archive.ubuntu.com/ubuntu/pool/main/g/gcc-9/gcc-9_9.4.0-1ubuntu1~20.04.2_amd64.deb:7b6f2e5aa58695b30a5e4d8e1c1e4f39bf5f7b28fc5db1609385e0630eac8c18"
  "gcc-9-base_9.4.0-1ubuntu1~20.04.2_amd64.deb:http://archive.ubuntu.com/ubuntu/pool/main/g/gcc-9/gcc-9-base_9.4.0-1ubuntu1~20.04.2_amd64.deb:7fb8300b83b99d2b65d8ccbf69119829789bc4204c450eb94cc6f666e3b4254e"
  "cpp-9_9.4.0-1ubuntu1~20.04.2_amd64.deb:http://archive.ubuntu.com/ubuntu/pool/main/g/gcc-9/cpp-9_9.4.0-1ubuntu1~20.04.2_amd64.deb:ed10bd0ab893389c21622d01415991466e5b20a0c57732308884180ec1f0a6e8"
  "libgcc-9-dev_9.4.0-1ubuntu1~20.04.2_amd64.deb:http://archive.ubuntu.com/ubuntu/pool/main/g/gcc-9/libgcc-9-dev_9.4.0-1ubuntu1~20.04.2_amd64.deb:f21b9daeefa0712b6c6f035face86f5ae9cef5079ae61570b84ebda0352db77e"
  "libisl22_0.22.1-1_amd64.deb:http://archive.ubuntu.com/ubuntu/pool/main/i/isl/libisl22_0.22.1-1_amd64.deb:67cadab06a50a29cde11c1c1d02847afbae6f0465686481c9106577777b88a44"
)

for entry in "${PACKAGES[@]}"; do
  name="${entry%%:*}"
  rest="${entry#*:}"
  url="${rest%:*}"
  sha="${rest##*:}"
  if [ ! -s "$DEBS/$name" ]; then
    echo "downloading $name"
    curl -fsSL --max-time 180 -o "$DEBS/$name" "$url"
  fi
  echo "$sha  $DEBS/$name" | sha256sum -c - >/dev/null
done

for f in "$DEBS"/*.deb; do
  ar p "$f" data.tar.xz | tar -xJ -C "$TOOL"
done

GCC="$TOOL/usr/bin/gcc-9"
B="$TOOL/usr/lib/gcc/x86_64-linux-gnu/9"
export LD_LIBRARY_PATH="$TOOL/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
"$GCC" --version | sed -n '1p'

CORE=(lapi lcode ldebug ldo ldump lfunc lgc llex lmem lobject lopcodes
      lparser lstate lstring ltable ltm lundump lvm lzio
      lauxlib lbaselib ldblib liolib lmathlib loslib ltablib lstrlib
      loadlib linit)

OBJ="$ROOT/build/lua51ref-gcc9-obj"
rm -rf "$OBJ"
mkdir -p "$OBJ"
objs=()
for n in "${CORE[@]}"; do
  "$GCC" -B"$B" -O2 -g -fPIC -DLUA_USE_LINUX -I"$SRC" \
    -c "$SRC/$n.c" -o "$OBJ/$n.o"
  objs+=("$OBJ/$n.o")
done

# -nostartfiles avoids needing the Ubuntu multiarch crti.o on this Fedora host;
# it does not change function code or .symtab.
"$GCC" -B"$B" -shared -nostartfiles -Wl,-soname,liblua51ref-gcc9.so \
  -o "$OUT/liblua51ref-gcc9.so" "${objs[@]}" -lm -ldl
rm -rf "$OBJ"

if [ ! -x "$ROOT/build/refexport" ]; then
  mkdir -p "$ROOT/build"
  cc -O2 -Wall -Wextra -o "$ROOT/build/refexport" "$ROOT/tools/refexport.c"
fi
"$ROOT/build/refexport" "$OUT/liblua51ref-gcc9.so" "$OUT/ref-functions-gcc9.json" \
  --lua-version "Lua 5.1.5" \
  --compiler "gcc 9.4.0 -O2 -g -fPIC -DLUA_USE_LINUX"

readelf -S "$OUT/liblua51ref-gcc9.so" | grep '\.symtab' >/dev/null
nm -D --defined-only "$OUT/liblua51ref-gcc9.so" | grep ' T lua_gettop$' >/dev/null
echo "built $OUT/liblua51ref-gcc9.so"
sha256sum "$OUT/liblua51ref-gcc9.so" "$OUT/ref-functions-gcc9.json"
