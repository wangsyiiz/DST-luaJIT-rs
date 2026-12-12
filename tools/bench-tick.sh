#!/usr/bin/env bash
# Tick-probe A/B driver: puc (game VM) vs jit, same server/cluster/mods.
#
# It deploys the current build through `dstjit install`, starts the server via
# `dstjit run`, waits for `World generated`, measures for --duration seconds,
# then shuts the server down through the console FIFO. The host log contains
# the `DSTJIT_TICK` window lines (every 600 ticks) and one `DSTJIT_TICK_TOTAL`
# line at clean exit; this script turns them into a p50/p95/p99 table.
#
# Usage:
#   tools/bench-tick.sh                        # puc + jit, 600s each
#   tools/bench-tick.sh --duration 30          # smoke run
#   tools/bench-tick.sh --modes puc            # one group
#   tools/bench-tick.sh --runs 2               # repeat each group
#
# Environment:
#   DSTJIT_SERVER_DIR   server install (default /home/jerry/source/dst-server)
#   DSTJIT_SAVES_ROOT   cluster root (default ~/.klei/DoNotStarveTogether)
#   DSTJIT_TICK_CLUSTER source cluster (default Cluster_TickProbe)
#   DSTJIT_TICK_OUT     output dir (default /tmp/dstjit-tick-probe)
#   DSTJIT_LUAJIT_LIB   libluajit for vm=jit (default artifacts/libluajit-p1a-p4-p6a.so)
#
# The source cluster is never modified: every run is a copy named
# Cluster_TickProbe_Bench. Cluster_Baseline is never read or written.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SERVER_DIR="${DSTJIT_SERVER_DIR:-/home/jerry/source/dst-server}"
SAVES_ROOT="${DSTJIT_SAVES_ROOT:-$HOME/.klei/DoNotStarveTogether}"
SRC_CLUSTER="${DSTJIT_TICK_CLUSTER:-Cluster_TickProbe}"
OUT="${DSTJIT_TICK_OUT:-/tmp/dstjit-tick-probe}"
WORK_CLUSTER="${DSTJIT_TICK_WORK_CLUSTER:-${SRC_CLUSTER}_Bench}"
DURATION=600
MODES="puc jit"
RUNS=1
STARTUP_TIMEOUT=300
KEEP_INSTALL=0
UNINSTALL_AFTER=1

usage() {
  sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
  case "$1" in
    --duration) DURATION="${2:?--duration needs seconds}"; shift 2 ;;
    --modes) MODES="${2:?--modes needs a list}"; shift 2 ;;
    --runs) RUNS="${2:?--runs needs a count}"; shift 2 ;;
    --out) OUT="${2:?--out needs a path}"; shift 2 ;;
    --cluster) SRC_CLUSTER="${2:?--cluster needs a name}"; shift 2 ;;
    --keep-install) KEEP_INSTALL=1; shift ;;
    --no-uninstall) UNINSTALL_AFTER=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1 (try --help)" >&2; exit 2 ;;
  esac
done

case "$DURATION" in ''|*[!0-9]*) echo "--duration must be an integer" >&2; exit 2 ;; esac
case "$RUNS" in ''|*[!0-9]*) echo "--runs must be an integer" >&2; exit 2 ;; esac
[ "$RUNS" -ge 1 ] || { echo "--runs must be >= 1" >&2; exit 2; }

BIN64="$SERVER_DIR/bin64"
LIB="$BIN64/lib64/dstjit"
EXE="$BIN64/dontstarve_dedicated_server_nullrenderer_x64"
BACKUP="${EXE}_1"
DSTJIT="$REPO/target/debug/dstjit"
SHIM="$REPO/target/debug/libdstjit_shim.so"
HOST="$REPO/target/debug/libdstjit_host.so"
SIGNATURES="$REPO/artifacts/signatures_server.json"
LUAJIT="${DSTJIT_LUAJIT_LIB:-$REPO/artifacts/libluajit-p1a-p4-p6a.so}"

need() { command -v "$1" >/dev/null 2>&1 || { echo "bench-tick: missing $1" >&2; exit 1; }; }
need cargo
need python3
need sha256sum

if [ ! -d "$SERVER_DIR" ]; then
  echo "bench-tick: server dir not found: $SERVER_DIR" >&2
  exit 1
fi

echo "== build =="
cargo build -p dstjit-host -p dstjit-shim -p dstjit-cli
[ -f "$SHIM" ] && [ -f "$HOST" ] && [ -x "$DSTJIT" ] || {
  echo "bench-tick: build products missing" >&2
  exit 1
}

if [ ! -f "$SIGNATURES" ]; then
  echo "bench-tick: missing $SIGNATURES (run tools/test-all.sh first)" >&2
  exit 1
fi
if [ ! -f "$LUAJIT" ]; then
  echo "bench-tick: missing LuaJIT artifact $LUAJIT" >&2
  exit 1
fi

mkdir -p "$OUT"
STAGE="$OUT/stage"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp -f "$SHIM" "$STAGE/libInjector.so"
cp -f "$HOST" "$STAGE/libdstjit_host.so"
cp -f "$LUAJIT" "$STAGE/libluajit.so"
cp -f "$SIGNATURES" "$STAGE/signatures_server.json"

if [ ! -d "$SAVES_ROOT/$SRC_CLUSTER" ]; then
  if [ -d "$SAVES_ROOT/Cluster_Baseline" ]; then
    echo "bench-tick: $SRC_CLUSTER missing; recreating it from Cluster_Baseline (read-only copy)"
    cp -a "$SAVES_ROOT/Cluster_Baseline" "$SAVES_ROOT/$SRC_CLUSTER"
  else
    echo "bench-tick: source cluster not found: $SAVES_ROOT/$SRC_CLUSTER" >&2
    exit 1
  fi
fi

# Remember whether the entry was already a dstjit wrapper; if we installed it
# ourselves we restore it at the end, otherwise leave the deployment in place.
WAS_WRAPPER=0
if [ -f "$EXE" ] && head -n 1 "$EXE" 2>/dev/null | grep -q 'dstjit-wrapper'; then
  WAS_WRAPPER=1
fi

ACTIVE_PID=""
cleanup() {
  local rc=$?
  if [ -n "$ACTIVE_PID" ] && kill -0 "$ACTIVE_PID" 2>/dev/null; then
    kill -TERM "$ACTIVE_PID" 2>/dev/null || true
    wait "$ACTIVE_PID" 2>/dev/null || true
  fi
  rm -rf "$SAVES_ROOT/$WORK_CLUSTER" 2>/dev/null || true
  if [ "$UNINSTALL_AFTER" -eq 1 ] && [ "$KEEP_INSTALL" -eq 0 ] && [ "$WAS_WRAPPER" -eq 0 ]; then
    "$DSTJIT" uninstall --dir "$SERVER_DIR" >/dev/null 2>&1 || true
  fi
  exit "$rc"
}
trap cleanup EXIT INT TERM

echo "== deploy =="
"$DSTJIT" install --dir "$SERVER_DIR" --from "$STAGE" --vm puc --yes
cat > "$LIB/dstjit.json" <<JSON
{
  "lua_vm_type": "game",
  "disable_jit_when_server": false,
  "disable_game_scripts_zip": false,
  "relocations": {},
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$LIB/signatures_server.json",
  "sentinel_dir": "$LIB"
}
JSON
cp -f "$SIGNATURES" "$LIB/signatures_server.json"
echo "signatures sha256=$(sha256sum "$LIB/signatures_server.json" | awk '{print $1}') (must be artifacts/signatures_server.json)"

run_one() {
  local mode="$1" trial="$2" vm="$3"
  local tag="$mode-$trial"
  local cluster_arg="$SAVES_ROOT/$WORK_CLUSTER"
  local log="$LIB/DSTJIT_${WORK_CLUSTER}_Master.log"
  local server_log="$SAVES_ROOT/$WORK_CLUSTER/Master/server_log.txt"
  local out="$OUT/$tag"
  local started world=0 t_world end_s

  rm -rf "$out"
  mkdir -p "$out"
  rm -rf "$SAVES_ROOT/$WORK_CLUSTER"
  cp -a "$SAVES_ROOT/$SRC_CLUSTER" "$SAVES_ROOT/$WORK_CLUSTER"
  rm -f "$SAVES_ROOT/$WORK_CLUSTER/Master/server_log.txt" \
        "$SAVES_ROOT/$WORK_CLUSTER/Master/server_chat_log.txt"
  rm -f "$LIB/dstjit.alive" 2>/dev/null || true
  rm -rf "$LIB/unsafedata" 2>/dev/null || true
  rm -f "$log"

  echo "== run $tag vm=$vm duration=${DURATION}s =="
  started=$(date +%s)
  (
    cd "$SERVER_DIR"
    DSTJIT_TICK_PROBE=1 \
    DSTJIT_LUAJIT_LIB="$LIB/libluajit.so" \
    SteamAppId=322330 SteamGameId=322330 \
      "$DSTJIT" run --dir "$SERVER_DIR" --cluster "$cluster_arg" \
        --shard Master --vm "$vm" --skip-sign
  ) > "$out/run.out" 2>&1 &
  ACTIVE_PID=$!

  local i
  for i in $(seq 1 $((STARTUP_TIMEOUT * 4))); do
    if ! kill -0 "$ACTIVE_PID" 2>/dev/null; then break; fi
    if grep -q 'World generated' "$log" 2>/dev/null \
       || grep -q 'World generated' "$server_log" 2>/dev/null; then
      world=1
      break
    fi
    sleep 0.25
  done
  if [ "$world" -ne 1 ]; then
    echo "bench-tick: $tag failed before World generated; tail:" >&2
    tail -n 40 "$out/run.out" >&2 || true
    tail -n 40 "$log" >&2 || true
    return 1
  fi

  t_world=$(date +%s)
  echo "world generated after $((t_world - started))s; measuring ${DURATION}s"
  local remaining="$DURATION"
  while [ "$remaining" -gt 0 ]; do
    if ! kill -0 "$ACTIVE_PID" 2>/dev/null; then
      echo "bench-tick: $tag server exited during measurement" >&2
      break
    fi
    sleep 1
    remaining=$((remaining - 1))
  done

  "$DSTJIT" cmd --dir "$SERVER_DIR" --cluster "$cluster_arg" --shard master \
    'c_shutdown()' >/dev/null 2>&1 || true
  for i in $(seq 1 240); do
    kill -0 "$ACTIVE_PID" 2>/dev/null || break
    sleep 0.5
  done
  if kill -0 "$ACTIVE_PID" 2>/dev/null; then
    echo "bench-tick: $tag did not exit after c_shutdown(); sending TERM" >&2
    kill -TERM "$ACTIVE_PID" 2>/dev/null || true
    for i in $(seq 1 20); do
      kill -0 "$ACTIVE_PID" 2>/dev/null || break
      sleep 0.5
    done
  fi
  wait "$ACTIVE_PID" 2>/dev/null || true
  ACTIVE_PID=""
  end_s=$(date +%s)

  cp -f "$log" "$out/host.log" 2>/dev/null || true
  cp -f "$server_log" "$out/server.log" 2>/dev/null || true
  echo "run $tag wall_after_world=$((end_s - t_world))s windows=$( (grep -c 'DSTJIT_TICK ' "$out/host.log" 2>/dev/null || true) )" \
    | tee "$out/status.txt"
  rm -rf "$SAVES_ROOT/$WORK_CLUSTER"
}

echo "== cases =="
for trial in $(seq 1 "$RUNS"); do
  for mode in $MODES; do
    case "$mode" in
      puc|game) run_one "puc" "$trial" puc ;;
      jit) run_one "jit" "$trial" jit ;;
      *) echo "unknown mode: $mode" >&2; exit 2 ;;
    esac
  done
done

echo "== summary =="
python3 - "$OUT" <<'PY'
import glob
import os
import re
import sys

out = sys.argv[1]
rows = []
windows = []

def parse_kv(line):
    data = {}
    for key, value in re.findall(r'(\w+)=([0-9.]+)', line):
        data[key] = float(value) if '.' in value else int(value)
    return data

for path in sorted(glob.glob(os.path.join(out, '*', 'host.log'))):
    tag = os.path.basename(os.path.dirname(path))
    text = open(path, encoding='utf-8', errors='replace').read()
    total = None
    for line in text.splitlines():
        if 'DSTJIT_TICK_TOTAL ' in line:
            total = parse_kv(line)
        elif 'DSTJIT_TICK ' in line:
            windows.append((tag,) + tuple(parse_kv(line).get(k, 0) for k in
                                           ('n', 'avg', 'p50', 'p95', 'p99', 'max')))
    if total is None:
        ws = [w for w in windows if w[0] == tag]
        if ws:
            n = sum(w[1] for w in ws)
            total = {
                'n': n,
                'avg': sum(w[2] * w[1] for w in ws) / n,
                'p50': sorted(w[3] for w in ws)[len(ws)//2],
                'p95': sorted(w[4] for w in ws)[len(ws)//2],
                'p99': sorted(w[5] for w in ws)[len(ws)//2],
                'max': max(w[6] for w in ws),
            }
    if total:
        rows.append((tag, int(total['n']), total['avg'], total['p50'],
                     total['p95'], total['p99'], total['max']))

if not rows:
    print('no DSTJIT_TICK data found', file=sys.stderr)
    sys.exit(1)

path = os.path.join(out, 'summary.csv')
with open(path, 'w', encoding='utf-8') as handle:
    handle.write('tag,ticks,avg_ms,p50_ms,p95_ms,p99_ms,max_ms\n')
    for row in rows:
        handle.write('%s,%d,%.3f,%.3f,%.3f,%.3f,%.3f\n' % row)

print()
print('| group | ticks | avg (ms) | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) |')
print('|---|---:|---:|---:|---:|---:|---:|')
for tag, n, avg, p50, p95, p99, mx in rows:
    print('| %s | %d | %.3f | %.3f | %.3f | %.3f | %.3f |' %
          (tag, n, avg, p50, p95, p99, mx))
print()
print('summary:', path)
PY

echo "logs: $OUT"
