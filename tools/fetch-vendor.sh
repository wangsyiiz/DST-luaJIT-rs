#!/usr/bin/env bash
# Fetch the pinned upstream sources used by the automated gate.
#
# Produces (all under the gitignored vendor/ tree):
#   vendor/lua-5.1.5/                     PUC Lua 5.1.5
#   vendor/luajit-2.1/                    LuaJIT v2.1 at a pinned commit
#   vendor/downloads/*.tar.gz             verified tarball cache
#   vendor/.{name}.sha256                 extraction markers
#
# Online mode downloads the tarballs; --offline takes local tarballs from
# DSTJIT_LUA_TARBALL / DSTJIT_LUAJIT_TARBALL. Both paths verify sha256.
#
# Usage:
#   tools/fetch-vendor.sh
#   tools/fetch-vendor.sh --offline
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VENDOR="$ROOT/vendor"
DOWNLOADS="$VENDOR/downloads"

LUA_NAME="lua-5.1.5"
LUA_URL="https://www.lua.org/ftp/lua-5.1.5.tar.gz"
LUA_SHA256="2640fc56a795f29d28ef15e13c34a47e223960b0240e8cb0a82d9b0738695333"

# Fixed commit on the LuaJIT v2.1 branch. A commit archive is used instead of
# refs/heads/v2.1 so the downloaded bytes are reproducible.
LUAJIT_COMMIT="b82d612fe6d4d9901e63cb9fb9d7ddd201b03180"
LUAJIT_NAME="luajit-2.1"
LUAJIT_URL="https://github.com/LuaJIT/LuaJIT/archive/${LUAJIT_COMMIT}.tar.gz"
LUAJIT_SHA256="f3d3ac2702e8fac5e7db30d8ac8092e5180113f769d6f5ae0ac88d1f79c2ae9e"
LUAJIT_TARBALL_NAME="luajit-${LUAJIT_COMMIT}.tar.gz"

OFFLINE=0

log()  { printf '[fetch-vendor] %s\n' "$*" >&2; }
die()  { printf '[fetch-vendor] ERROR: %s\n' "$*" >&2; exit 1; }

usage() {
  cat <<'EOF'
usage: tools/fetch-vendor.sh [--offline]

  --offline   do not use the network; take tarballs from
              DSTJIT_LUA_TARBALL and DSTJIT_LUAJIT_TARBALL (sha256 checked)
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --offline) OFFLINE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown argument: $1 (try --help)" ;;
  esac
done

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

actual_sha() {
  sha256sum "$1" | awk '{print $1}'
}

# verify_sha FILE EXPECTED LABEL
verify_sha() {
  local file="$1" expected="$2" label="$3" actual
  [ -s "$file" ] || die "$label: tarball not found or empty: $file"
  actual="$(actual_sha "$file")"
  if [ "$actual" != "$expected" ]; then
    printf '[fetch-vendor] 校验失败: %s\n' "$label" >&2
    printf '  文件:        %s\n' "$file" >&2
    printf '  期望 sha256: %s\n' "$expected" >&2
    printf '  实际 sha256: %s\n' "$actual" >&2
    exit 1
  fi
}

have_marker() {
  local marker="$1" sha="$2" dest="$3" key="$4"
  [ -d "$dest" ] && [ -f "$key" ] && [ "$(cat "$marker" 2>/dev/null || true)" = "$sha" ]
}

# obtain_tarball URL SHA DEST ENV_PATH LABEL -> prints the tarball path
obtain_tarball() {
  local url="$1" sha="$2" dest="$3" env_path="$4" label="$5"
  if [ -n "$env_path" ]; then
    [ -s "$env_path" ] || die "$label: local tarball does not exist: $env_path"
    verify_sha "$env_path" "$sha" "$label (local)"
    mkdir -p "$DOWNLOADS"
    if [ "$env_path" != "$dest" ]; then
      cp -f "$env_path" "$dest"
    fi
    printf '%s\n' "$dest"
    return 0
  fi
  if [ -s "$dest" ]; then
    local cached
    cached="$(actual_sha "$dest")"
    if [ "$cached" = "$sha" ]; then
      printf '%s\n' "$dest"
      return 0
    fi
    log "$label: cached tarball has wrong sha256, re-downloading"
    rm -f "$dest"
  fi
  [ "$OFFLINE" -eq 1 ] && die "$label: --offline needs $env_path or a valid cache at $dest"
  mkdir -p "$DOWNLOADS"
  log "downloading $label"
  log "  $url"
  if ! curl -fsSL --proto '=https' --retry 3 --retry-delay 2 --connect-timeout 30 \
      -o "$dest.tmp" "$url"; then
    rm -f "$dest.tmp"
    die "$label: download failed: $url (use --offline with a local tarball)"
  fi
  mv "$dest.tmp" "$dest"
  verify_sha "$dest" "$sha" "$label"
  printf '%s\n' "$dest"
}

check_lua_version() {
  local src="$1/src/lua.h" release version
  [ -f "$src" ] || die "Lua source tree incomplete: $1 (missing src/lua.h)"
  release="$(sed -n 's/^#define LUA_RELEASE[[:space:]]*"\(.*\)"/\1/p' "$src")"
  version="$(sed -n 's/^#define LUA_VERSION[[:space:]]*"\(.*\)"/\1/p' "$src")"
  case "$release" in
    "Lua 5.1.5") ;;
    *) die "unexpected Lua release in $1: '$release' (want Lua 5.1.5)" ;;
  esac
  log "Lua: $release (version $version)"
}

check_luajit_version() {
  local dir="$1" relver rolling
  relver="$(cat "$dir/.relver" 2>/dev/null || true)"
  rolling="$(sed -n 's/^#define LUAJIT_VERSION[[:space:]]*"\(.*\)"/\1/p' \
    "$dir/src/luajit_rolling.h" 2>/dev/null || true)"
  case "$relver" in
    ""|*[!0-9]*) die "unexpected LuaJIT .relver in $dir: '$relver'" ;;
  esac
  case "$rolling" in
    "LuaJIT 2.1"*) ;;
    *) die "unexpected LuaJIT version header in $dir: '$rolling'" ;;
  esac
  log "LuaJIT: $rolling (rolling build id $relver, commit ${LUAJIT_COMMIT:0:12})"
}

ensure_lua() {
  local dest="$VENDOR/$LUA_NAME"
  local marker="$VENDOR/.lua-5.1.5.sha256"
  local tarball
  if have_marker "$marker" "$LUA_SHA256" "$dest" "$dest/src/lua.h"; then
    log "PUC Lua 5.1.5 already vendored and verified, skipping"
    check_lua_version "$dest"
    return 0
  fi
  tarball="$(obtain_tarball "$LUA_URL" "$LUA_SHA256" \
    "$DOWNLOADS/lua-5.1.5.tar.gz" "${DSTJIT_LUA_TARBALL:-}" "PUC Lua 5.1.5")"
  log "extracting PUC Lua 5.1.5 -> vendor/$LUA_NAME"
  rm -rf "$dest"
  mkdir -p "$dest"
  tar -xzf "$tarball" -C "$dest" --strip-components=1
  check_lua_version "$dest"
  printf '%s\n' "$LUA_SHA256" > "$marker"
}

ensure_luajit() {
  local dest="$VENDOR/$LUAJIT_NAME"
  local marker="$VENDOR/.$LUAJIT_NAME.sha256"
  local tarball
  if have_marker "$marker" "$LUAJIT_SHA256" "$dest" "$dest/src/luajit_rolling.h"; then
    log "LuaJIT v2.1 ($LUAJIT_COMMIT) already vendored and verified, skipping"
    check_luajit_version "$dest"
    return 0
  fi
  tarball="$(obtain_tarball "$LUAJIT_URL" "$LUAJIT_SHA256" \
    "$DOWNLOADS/$LUAJIT_TARBALL_NAME" "${DSTJIT_LUAJIT_TARBALL:-}" "LuaJIT v2.1 @ $LUAJIT_COMMIT")"
  log "extracting LuaJIT v2.1 -> vendor/$LUAJIT_NAME"
  rm -rf "$dest"
  mkdir -p "$dest"
  tar -xzf "$tarball" -C "$dest" --strip-components=1
  check_luajit_version "$dest"
  printf '%s\n' "$LUAJIT_SHA256" > "$marker"
}

need_cmd sha256sum
need_cmd tar
if [ "$OFFLINE" -eq 0 ]; then
  need_cmd curl
fi

mkdir -p "$VENDOR"
log "pinned sources:"
log "  PUC Lua 5.1.5  sha256 $LUA_SHA256"
log "  LuaJIT v2.1    commit $LUAJIT_COMMIT"
log "                 sha256 $LUAJIT_SHA256"

ensure_lua
ensure_luajit

cat > "$VENDOR/MANIFEST" <<EOF
# generated by tools/fetch-vendor.sh - do not edit
lua-5.1.5.url=$LUA_URL
lua-5.1.5.sha256=$LUA_SHA256
luajit-2.1.url=$LUAJIT_URL
luajit-2.1.commit=$LUAJIT_COMMIT
luajit-2.1.sha256=$LUAJIT_SHA256
EOF

log "vendor sources ready"
