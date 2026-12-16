#!/bin/sh
# 将 DSTJIT_SERVE_* 环境变量转换为 `dstjit serve` 启动参数。
# 非 serve 子命令、或显式传入额外 serve 参数的用法原样 exec。
set -eu

DSTJIT_BIN="${DSTJIT_BIN:-/usr/local/bin/dstjit}"

if [ "$#" -eq 0 ]; then
  set -- serve
fi

if [ "$1" != "serve" ] || [ "$#" -gt 1 ]; then
  exec "$DSTJIT_BIN" "$@"
fi

parse_bool() {
  name="$1"
  raw="$2"
  default="$3"
  value=$(printf '%s' "$raw" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
  if [ -z "$value" ]; then
    printf '%s' "$default"
    return 0
  fi
  lower=$(printf '%s' "$value" | tr '[:upper:]' '[:lower:]')
  case "$lower" in
    1|true|yes|on)
      printf '1'
      ;;
    0|false|no|off)
      printf '0'
      ;;
    *)
      echo "docker-entrypoint: invalid boolean for $name: $raw (expected 1/true/yes/on or 0/false/no/off)" >&2
      exit 2
      ;;
  esac
}

DSTJIT_SERVE_LAN=$(parse_bool DSTJIT_SERVE_LAN "${DSTJIT_SERVE_LAN:-}" 1)
DSTJIT_SERVE_GIT=$(parse_bool DSTJIT_SERVE_GIT "${DSTJIT_SERVE_GIT:-}" 1)
DSTJIT_SERVE_MCP=$(parse_bool DSTJIT_SERVE_MCP "${DSTJIT_SERVE_MCP:-}" 1)

set -- serve --dir /server
if [ -n "${DSTJIT_SERVE_BIND:-}" ]; then
  set -- "$@" --bind "$DSTJIT_SERVE_BIND"
fi
if [ "$DSTJIT_SERVE_LAN" = "1" ]; then
  set -- "$@" --lan
fi
if [ "$DSTJIT_SERVE_GIT" = "0" ]; then
  set -- "$@" --no-git
fi
if [ "$DSTJIT_SERVE_MCP" = "1" ]; then
  set -- "$@" --mcp
fi
static_dir="${DSTJIT_SERVE_STATIC_DIR:-/usr/local/share/dstjit/web}"
if [ -n "$static_dir" ]; then
  set -- "$@" --static-dir "$static_dir"
fi
saves_root="${DSTJIT_SERVE_SAVES_ROOT:-/home/steam/.klei/DoNotStarveTogether}"
if [ -n "$saves_root" ]; then
  set -- "$@" --saves-root "$saves_root"
fi
if [ -n "${DSTJIT_SERVE_ADVERTISE_IP:-}" ]; then
  set -- "$@" --advertise-ip "$DSTJIT_SERVE_ADVERTISE_IP"
fi

exec "$DSTJIT_BIN" "$@"
