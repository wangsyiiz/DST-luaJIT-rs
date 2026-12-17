#!/usr/bin/env bash
# One command for every automated gate in this repository.
#
# Usage:
#   tools/test-all.sh [--skip-build] [--offline] [--jobs N]
#
# Steps (in order, stop at the first failure):
#   1. tools/fetch-vendor.sh            pinned PUC Lua + LuaJIT sources
#   2. tools/build-ref.sh               artifacts/liblua51ref-gcc9.so + JSON
#   3. tools/build-luajit.sh (x5)       base / p1a / p3 / p1a+p4 / p1a+p4+p6a
#   4. cargo build --workspace
#   5. cargo test --workspace
#   6. python3 tools/authz-test.py
#   7. python3 tools/{p1a,p3,p4,p6a,p6b}-test.py (+ p1a/p4 on the combined build)
#   8. python3 tools/luajit-smoke.py
#   9. python3 tools/check-tick-probe.py (fake serve + fake shard log -> /api/tick)
#  10. python3 tools/gen-item-catalog.py (rebuild check, count > 1000)
#  11. tools/check-single-impl.sh (server binary spawned only by run::spawn_shard)
#
# --skip-build reuses the existing vendor/ and artifacts/ trees and only runs
# the cargo build/tests plus the Python gates.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOOLS="$ROOT/tools"
ARTIFACTS="$ROOT/artifacts"

SKIP_BUILD=0
OFFLINE=0
JOBS="${DSTJIT_JOBS:-$(nproc 2>/dev/null || echo 1)}"

usage() {
  cat <<'EOF'
usage: tools/test-all.sh [options]

  --skip-build   reuse existing artifacts/vendor, skip steps 1-3
  --offline      pass --offline to fetch-vendor.sh; use local tarballs from
                 DSTJIT_LUA_TARBALL / DSTJIT_LUAJIT_TARBALL
  --jobs N       parallelism for cargo and the LuaJIT make builds (default: nproc)
  -h, --help     show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --offline) OFFLINE=1; shift ;;
    --jobs)
      [ $# -ge 2 ] || { echo "--jobs needs a value" >&2; exit 2; }
      JOBS="$2"; shift 2 ;;
    --jobs=*) JOBS="${1#--jobs=}"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1 (try --help)" >&2; exit 2 ;;
  esac
done

case "$JOBS" in
  ''|*[!0-9]*) echo "--jobs must be a positive integer, got '$JOBS'" >&2; exit 2 ;;
esac
[ "$JOBS" -ge 1 ] || { echo "--jobs must be >= 1" >&2; exit 2; }
export DSTJIT_JOBS="$JOBS"

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || {
    echo "test-all: missing required command: $1" >&2
    exit 1
  }
}
need_cmd bash
need_cmd cargo
need_cmd python3
[ "$SKIP_BUILD" -eq 1 ] || need_cmd make

now_ms() { date +%s%3N; }

STEP_NAMES=()
STEP_NUMS=()
STEP_RESULTS=()
STEP_MS=()
FAILED_STEP=""
STEP_NUM=1

run_step() {
  local name="$1"; shift
  local idx="$STEP_NUM"
  STEP_NUM=$(( STEP_NUM + 1 ))
  local t0 t1 ms rc
  printf '\n===== [%d] %s =====\n' "$idx" "$name"
  t0="$(now_ms)"
  set +e
  "$@"
  rc=$?
  set -e
  t1="$(now_ms)"
  ms=$(( t1 - t0 ))
  STEP_NAMES+=("$name")
  STEP_NUMS+=("$idx")
  STEP_MS+=("$ms")
  if [ "$rc" -eq 0 ]; then
    STEP_RESULTS+=("OK")
    printf -- '----- [%d] OK: %s (%s)\n' "$idx" "$name" "$(fmt_ms "$ms")"
  else
    STEP_RESULTS+=("FAIL")
    FAILED_STEP="$name"
    printf -- '----- [%d] FAILED: %s (exit %d, %s)\n' "$idx" "$name" "$rc" "$(fmt_ms "$ms")" >&2
  fi
  return "$rc"
}

fmt_ms() {
  local ms="$1"
  printf '%d.%03ds' "$(( ms / 1000 ))" "$(( ms % 1000 ))"
}

fetch_vendor() {
  local args=()
  [ "$OFFLINE" -eq 1 ] && args+=(--offline)
  "$TOOLS/fetch-vendor.sh" "${args[@]}"
}

build_luajit_all() {
  "$TOOLS/build-luajit.sh" || return
  "$TOOLS/build-luajit.sh" --with-patches p1a || return
  "$TOOLS/build-luajit.sh" --with-patches p3 || return
  "$TOOLS/build-luajit.sh" --with-patches p1a,p4 || return
  "$TOOLS/build-luajit.sh" --with-patches p1a,p4,p6a || return
}

cargo_build() {
  cargo build --workspace -j "$JOBS"
}

cargo_test() {
  cargo test --workspace -j "$JOBS"
}

python_patch_tests() {
  python3 "$TOOLS/p1a-test.py" || return
  python3 "$TOOLS/p3-test.py" || return
  python3 "$TOOLS/p4-test.py" || return
  # P1a and P4 must still hold on the combined P1a+P4+P6a library.
  LUAJIT_TEST_LIB="$ARTIFACTS/libluajit-p1a-p4-p6a.so" \
    python3 "$TOOLS/p1a-test.py" || return
  LUAJIT_TEST_LIB="$ARTIFACTS/libluajit-p1a-p4-p6a.so" \
    python3 "$TOOLS/p4-test.py" || return
  python3 "$TOOLS/p6a-test.py" || return
  python3 "$TOOLS/p6b-test.py" || return
}

item_catalog_rebuild() {
  python3 "$TOOLS/gen-item-catalog.py" || return
  python3 - "$ARTIFACTS/items_catalog.json" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as handle:
    data = json.load(handle)
count = len(data.get("items", []))
assert count > 1000, f"items_catalog only has {count} items"
print(f"items_catalog: {count} items")
PY
}

check_artifacts_for_skip_build() {
  local missing=0 f
  local needed=(
    liblua51ref-gcc9.so
    ref-functions-gcc9.json
    libluajit.so
    libluajit-p1a.so
    libluajit-p3.so
    libluajit-p1a-p4.so
    libluajit-p1a-p4-p6a.so
  )
  for f in "${needed[@]}"; do
    if [ ! -s "$ARTIFACTS/$f" ]; then
      echo "test-all: --skip-build needs artifacts/$f (run without --skip-build first)" >&2
      missing=1
    fi
  done
  [ "$missing" -eq 0 ]
}

printf 'test-all: root=%s jobs=%s skip_build=%s offline=%s\n' \
  "$ROOT" "$JOBS" "$SKIP_BUILD" "$OFFLINE"

if [ "$SKIP_BUILD" -eq 1 ]; then
  check_artifacts_for_skip_build || exit 1
  STEP_NUM=4
  printf '\n===== [1-3] skipped (--skip-build: reusing vendor/ and artifacts/) =====\n'
else
  run_step "fetch vendor sources (sha256 pinned)" fetch_vendor || true
  if [ -z "$FAILED_STEP" ]; then
    run_step "build PUC Lua 5.1.5 reference" "$TOOLS/build-ref.sh" || true
  fi
  if [ -z "$FAILED_STEP" ]; then
    run_step "build LuaJIT artifacts (base,p1a,p3,p1a+p4,p1a+p4+p6a)" build_luajit_all || true
  fi
fi

if [ -z "$FAILED_STEP" ]; then
  run_step "cargo build --workspace" cargo_build || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "cargo test --workspace" cargo_test || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "python3 tools/authz-test.py" python3 "$TOOLS/authz-test.py" || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "python3 tools/{p1a,p3,p4,p6a,p6b}-test.py" python_patch_tests || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "python3 tools/luajit-smoke.py" python3 "$TOOLS/luajit-smoke.py" || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "python3 tools/check-tick-probe.py" python3 "$TOOLS/check-tick-probe.py" || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "python3 tools/gen-item-catalog.py (rebuild check)" item_catalog_rebuild || true
fi
if [ -z "$FAILED_STEP" ]; then
  run_step "tools/check-single-impl.sh" "$TOOLS/check-single-impl.sh" || true
fi

printf '\n================ test-all summary ================\n'
printf '%-4s %-44s %-7s %10s\n' '#' 'step' 'result' 'time'
printf '%-4s %-44s %-7s %10s\n' '---' '----' '------' '----'
if [ "$SKIP_BUILD" -eq 1 ]; then
  printf '%-4s %-44s %-7s %10s\n' '1-3' 'vendor + artifact builds' 'SKIP' '-'
fi
for i in "${!STEP_NAMES[@]}"; do
  printf '%-4d %-44s %-7s %10s\n' \
    "${STEP_NUMS[$i]}" "${STEP_NAMES[$i]}" "${STEP_RESULTS[$i]}" "$(fmt_ms "${STEP_MS[$i]}")"
done
printf '==================================================\n'

if [ -n "$FAILED_STEP" ]; then
  printf 'test-all: FAILED at step: %s\n' "$FAILED_STEP" >&2
  exit 1
fi
printf 'test-all: ALL GREEN\n'
