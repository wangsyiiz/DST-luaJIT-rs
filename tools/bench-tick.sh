#!/usr/bin/env bash
# Tick-probe A/B driver: puc (game VM) vs jit, same server/cluster/mods.
#
# It deploys the current build through `dstjit install`, starts `dstjit serve`
# with `--tick-probe`, starts the shard through `/api/server/start`, waits for
# `World generated`, measures for --duration seconds, shuts the shard down
# through the console API, then reads the summary from `/api/tick`. The host
# log is never grepped for tick data.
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

cleanup() {
  local rc=$?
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
  "tick_probe": true,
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
  local out="$OUT/$tag"

  rm -rf "$out"
  mkdir -p "$out"
  rm -rf "$SAVES_ROOT/$WORK_CLUSTER"
  cp -a "$SAVES_ROOT/$SRC_CLUSTER" "$SAVES_ROOT/$WORK_CLUSTER"
  rm -f "$SAVES_ROOT/$WORK_CLUSTER/Master/server_log.txt" \
        "$SAVES_ROOT/$WORK_CLUSTER/Master/server_chat_log.txt"
  rm -f "$LIB/dstjit.alive" 2>/dev/null || true
  rm -rf "$LIB/unsafedata" 2>/dev/null || true

  echo "== run $tag vm=$vm duration=${DURATION}s =="
  if ! python3 - "$DSTJIT" "$SERVER_DIR" "$SAVES_ROOT" "$WORK_CLUSTER" "$vm" \
      "$DURATION" "$out" "$LIB/libluajit.so" "$STARTUP_TIMEOUT" <<'PY'
import json
import os
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

dstjit, server_dir, saves_root, cluster, vm, duration, out, luajit, startup_timeout = (
    sys.argv[1:]
)
duration = int(duration)
startup_timeout = int(startup_timeout)
out = Path(out)
out.mkdir(parents=True, exist_ok=True)

sock = socket.socket()
sock.bind(("127.0.0.1", 0))
port = sock.getsockname()[1]
sock.close()

env = os.environ.copy()
env["DSTJIT_LUAJIT_LIB"] = luajit
env["SteamAppId"] = "322330"
env["SteamGameId"] = "322330"

serve_out = (out / "serve.out").open("w", encoding="utf-8")
serve = subprocess.Popen(
    [
        dstjit,
        "serve",
        "--dir",
        server_dir,
        "--bind",
        f"127.0.0.1:{port}",
        "--saves-root",
        saves_root,
        "--tick-probe",
        "--tick-history",
        "2000",
    ],
    stdout=serve_out,
    stderr=subprocess.STDOUT,
    env=env,
)

def http(method, path, body=None):
    data = None
    headers = {}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}", data=data, method=method, headers=headers
    )
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()

def get_json(path):
    status, body = http("GET", path)
    if status != 200:
        raise RuntimeError(f"GET {path}: {status} {body}")
    return json.loads(body)

def wait(description, timeout, predicate):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            value = predicate()
        except Exception as error:  # noqa: BLE001
            last = repr(error)
            time.sleep(0.1)
            continue
        if value:
            return value
        last = value
        time.sleep(0.25)
    raise RuntimeError(f"timeout waiting for {description}; last={last!r}")

started = time.time()
try:
    wait("serve health", 15, lambda: http("GET", "/api/health")[0] == 200)
    status, body = http("POST", f"/api/saves/{cluster}/apply", {})
    if status != 200:
        raise RuntimeError(f"apply save: {status} {body}")
    status, body = http(
        "POST",
        "/api/server/start",
        {"vm": vm, "shard": "Master", "skip_sign": True},
    )
    if status != 200:
        raise RuntimeError(f"start: {status} {body}")

    def world_generated():
        state = get_json("/api/state")
        if not state.get("running"):
            raise RuntimeError("server exited before World generated")
        status, body = http("GET", "/api/logs?shard=Master&lines=400")
        if status != 200:
            return False
        lines = json.loads(body).get("lines", [])
        return any("World generated" in line for line in lines)

    wait("World generated", startup_timeout, world_generated)
    world_at = time.time()
    print(f"world generated after {world_at - started:.0f}s; measuring {duration}s")

    remaining = duration
    while remaining > 0:
        if not get_json("/api/state").get("running"):
            print("server exited during measurement", file=sys.stderr)
            break
        time.sleep(1)
        remaining -= 1

    status, _ = http(
        "POST", "/api/console/cmd", {"text": "c_shutdown()", "shard": "Master"}
    )
    if status != 200:
        http("POST", "/api/server/stop", {"graceful": False, "timeout_s": 5})
    wait("server exit", 120, lambda: not get_json("/api/state").get("running"))
    measured_at = time.time()

    def tick_ready():
        value = get_json("/api/tick?shard=Master")
        shards = value.get("shards") or []
        if not shards:
            return None
        if shards[0].get("total") is None and not shards[0].get("series"):
            return None
        return value

    tick = wait("tick summary", 10, tick_ready)
    (out / "tick.json").write_text(json.dumps(tick, indent=2) + "\n", encoding="utf-8")
    total = tick["shards"][0].get("total")
    if total is None and tick["shards"][0].get("series"):
        total = tick["shards"][0]["series"][-1]
    status = {
        "tag": out.name,
        "vm": vm,
        "world_generated_s": round(world_at - started, 1),
        "measured_s": round(measured_at - world_at, 1),
        "total": total,
        "series_windows": len(tick["shards"][0].get("series", [])),
    }
    (out / "status.json").write_text(json.dumps(status, indent=2) + "\n", encoding="utf-8")
    if total:
        print(
            "tick total n=%d avg=%.3f p50=%.3f p95=%.3f p99=%.3f max=%.3f"
            % (
                total["n"],
                total["avg"],
                total["p50"],
                total["p95"],
                total["p99"],
                total["max"],
            )
        )
finally:
    try:
        http("POST", "/api/server/stop", {"graceful": False, "timeout_s": 3})
    except Exception:
        pass
    serve.terminate()
    try:
        serve.wait(timeout=10)
    except subprocess.TimeoutExpired:
        serve.kill()
        serve.wait(timeout=5)
    serve_out.close()
PY
  then
    echo "bench-tick: $tag failed; see $out/serve.out" >&2
    tail -n 40 "$out/serve.out" >&2 || true
    return 1
  fi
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
import json
import os
import sys

out = sys.argv[1]
rows = []

for path in sorted(glob.glob(os.path.join(out, '*', 'tick.json'))):
    tag = os.path.basename(os.path.dirname(path))
    data = json.load(open(path, encoding='utf-8'))
    if not data.get('enabled') or not data.get('shards'):
        continue
    shard = data['shards'][0]
    total = shard.get('total')
    if total is None and shard.get('series'):
        total = shard['series'][-1]
    if total:
        rows.append((tag, int(total['n']), total['avg'], total['p50'],
                     total['p95'], total['p99'], total['max']))

if not rows:
    print('no /api/tick data found', file=sys.stderr)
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
