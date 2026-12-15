#!/usr/bin/env bash
# Package the release zip pair + SHA256SUMS for GitHub CI/release.
#
# Outputs (default dist-release/):
#   dstjit-jit-linux-x64.zip
#   dstjit-cli-linux-x64.zip
#   SHA256SUMS
#
# Inputs and defaults (override via env):
#   DSTJIT_CLI_BIN     target/release/dstjit
#   DSTJIT_HOST_SO     target/release/libdstjit_host.so
#   DSTJIT_SHIM_SO     target/release/libdstjit_shim.so  (packaged as libInjector.so)
#   DSTJIT_LUAJIT_SO   artifacts/libluajit-p1a-p4-p6a.so
#   DSTJIT_REF_SO      artifacts/liblua51ref-gcc9.so
#   DSTJIT_SIGNATURES  artifacts/signatures_server.json
#   DSTJIT_OUT_DIR     dist-release
#   DSTJIT_VERSION / DSTJIT_GIT_COMMIT  optional VERSION overrides
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

CLI_BIN="${DSTJIT_CLI_BIN:-$ROOT/target/release/dstjit}"
HOST_SO="${DSTJIT_HOST_SO:-$ROOT/target/release/libdstjit_host.so}"
SHIM_SO="${DSTJIT_SHIM_SO:-$ROOT/target/release/libdstjit_shim.so}"
LUAJIT_SO="${DSTJIT_LUAJIT_SO:-$ROOT/artifacts/libluajit-p1a-p4-p6a.so}"
REF_SO="${DSTJIT_REF_SO:-$ROOT/artifacts/liblua51ref-gcc9.so}"
SIGNATURES="${DSTJIT_SIGNATURES:-$ROOT/artifacts/signatures_server.json}"
OUT_DIR="${DSTJIT_OUT_DIR:-$ROOT/dist-release}"
VERSION="${DSTJIT_VERSION:-}"
COMMIT="${DSTJIT_GIT_COMMIT:-}"

usage() {
  cat <<'EOF'
usage: tools/package-release.sh [--out DIR] [--version VER] [--commit HASH]

  --out DIR       output directory (default: dist-release/)
  --version VER   VERSION file version (default: from dstjit --version or env)
  --commit HASH   VERSION file commit (default: from dstjit --version or env)
  -h, --help      show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --out)
      [ $# -ge 2 ] || { echo "--out needs a value" >&2; exit 2; }
      OUT_DIR="$2"; shift 2 ;;
    --out=*) OUT_DIR="${1#--out=}"; shift ;;
    --version)
      [ $# -ge 2 ] || { echo "--version needs a value" >&2; exit 2; }
      VERSION="$2"; shift 2 ;;
    --version=*) VERSION="${1#--version=}"; shift ;;
    --commit)
      [ $# -ge 2 ] || { echo "--commit needs a value" >&2; exit 2; }
      COMMIT="$2"; shift 2 ;;
    --commit=*) COMMIT="${1#--commit=}"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1 (try --help)" >&2; exit 2 ;;
  esac
done

die() { printf '[package-release] ERROR: %s\n' "$*" >&2; exit 1; }

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}
need_cmd zip
need_cmd sha256sum

missing=()
for path in "$CLI_BIN" "$HOST_SO" "$SHIM_SO" "$LUAJIT_SO" "$REF_SO" "$SIGNATURES"; do
  if [ ! -f "$path" ]; then
    missing+=("$path")
  fi
done
if [ "${#missing[@]}" -gt 0 ]; then
  printf '[package-release] ERROR: missing required build outputs:\n' >&2
  for path in "${missing[@]}"; do
    printf '  - %s\n' "$path" >&2
  done
  exit 1
fi

if [ ! -x "$CLI_BIN" ]; then
  die "dstjit binary is not executable: $CLI_BIN"
fi

detect_version() {
  local out ver commit
  out="$("$CLI_BIN" --version 2>/dev/null || true)"
  # format: dstjit <version> (<commit>)
  ver="$(printf '%s\n' "$out" | sed -n 's/^dstjit[[:space:]]\{1,\}\([^[:space:]]*\).*/\1/p' | head -n1)"
  commit="$(printf '%s\n' "$out" | sed -n 's/.*(\([^()]*\)).*/\1/p' | head -n1)"
  printf '%s\n%s\n' "$ver" "$commit"
}

if [ -z "$VERSION" ] || [ -z "$COMMIT" ]; then
  detected="$(detect_version)"
  detected_version="$(printf '%s\n' "$detected" | sed -n '1p')"
  detected_commit="$(printf '%s\n' "$detected" | sed -n '2p')"
  [ -n "$VERSION" ] || VERSION="$detected_version"
  [ -n "$COMMIT" ] || COMMIT="$detected_commit"
fi
if [ -z "$VERSION" ]; then
  VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/dstjit-cli/Cargo.toml" | head -n1)"
fi
if [ -z "$COMMIT" ]; then
  COMMIT="$(git -C "$ROOT" rev-parse --short=12 HEAD 2>/dev/null || true)"
fi
[ -n "$VERSION" ] || die "cannot determine version (pass --version or set DSTJIT_VERSION)"
[ -n "$COMMIT" ] || COMMIT="unknown"

WORK="$(mktemp -d "${TMPDIR:-/tmp}/dstjit-package.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

JIT_STAGE="$WORK/jit"
CLI_STAGE="$WORK/cli"
mkdir -p "$JIT_STAGE" "$CLI_STAGE"

printf 'version=%s\ncommit=%s\n' "$VERSION" "$COMMIT" > "$WORK/VERSION"

cp "$SHIM_SO" "$JIT_STAGE/libInjector.so"
cp "$HOST_SO" "$JIT_STAGE/libdstjit_host.so"
cp "$LUAJIT_SO" "$JIT_STAGE/libluajit-p1a-p4-p6a.so"
cp "$REF_SO" "$JIT_STAGE/liblua51ref-gcc9.so"
cp "$SIGNATURES" "$JIT_STAGE/signatures_server.json"
cp "$WORK/VERSION" "$JIT_STAGE/VERSION"

cp "$CLI_BIN" "$CLI_STAGE/dstjit"
chmod 755 "$CLI_STAGE/dstjit"
cp "$WORK/VERSION" "$CLI_STAGE/VERSION"

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
rm -f "$OUT_DIR/dstjit-jit-linux-x64.zip" \
  "$OUT_DIR/dstjit-cli-linux-x64.zip" \
  "$OUT_DIR/SHA256SUMS"

(
  cd "$JIT_STAGE"
  zip -q -X "$OUT_DIR/dstjit-jit-linux-x64.zip" \
    libInjector.so \
    libdstjit_host.so \
    libluajit-p1a-p4-p6a.so \
    liblua51ref-gcc9.so \
    signatures_server.json \
    VERSION
)
(
  cd "$CLI_STAGE"
  zip -q -X "$OUT_DIR/dstjit-cli-linux-x64.zip" dstjit VERSION
)
(
  cd "$OUT_DIR"
  sha256sum dstjit-jit-linux-x64.zip dstjit-cli-linux-x64.zip > SHA256SUMS
)

printf '[package-release] version=%s commit=%s\n' "$VERSION" "$COMMIT"
printf '[package-release] out=%s\n' "$OUT_DIR"
(
  cd "$OUT_DIR"
  while read -r hash name; do
    [ -n "${name:-}" ] || continue
    printf '[package-release] %s  %s\n' "$hash" "$name"
  done < SHA256SUMS
)
