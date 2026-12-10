#!/bin/bash
# #12a real-server acceptance driver.
# Deploys the shim/host/LuaJIT next to the dedicated server, runs four
# master-only cases, copies logs back into the workspace, then restores the exe.
set -u

REPO="/home/jerry/orca/workspaces/DST-luaJIT-rs/arch"
BIN="/home/jerry/source/dst-server/bin64"
KLEI="/home/jerry/.klei/DoNotStarveTogether"
BASE_CLUSTER="Cluster_DSTJIT10_Base"
OUTDIR="$REPO/artifacts/dstjit12"
SIG="$REPO/artifacts/signatures_server.json"
P4_LIB="${DSTJIT12_LUAJIT_LIB:-$REPO/artifacts/libluajit-p1a-p4.so}"
BAD_SIG="/tmp/dstjit12-bad-hotfix.json"

mkdir -p "$OUTDIR"
rm -f "$OUTDIR"/*.log "$OUTDIR"/*.out "$OUTDIR"/*.txt 2>/dev/null || true

# --- deployment ---------------------------------------------------------
if [ ! -e "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1" ]; then
  mv "$BIN/dontstarve_dedicated_server_nullrenderer_x64" \
     "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1"
fi

cat > "$BIN/dontstarve_dedicated_server_nullrenderer_x64" <<'WRAP'
#!/bin/bash
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$DIR" || exit 1
export LD_LIBRARY_PATH="$DIR/lib64${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_PRELOAD="$DIR/lib64/libdstjit_shim.so${LD_PRELOAD:+:$LD_PRELOAD}"
export DSTJIT_LOG_PATH="$DIR/DSTJIT_master.log"
exec "$DIR/dontstarve_dedicated_server_nullrenderer_x64_1" "$@"
WRAP
chmod +x "$BIN/dontstarve_dedicated_server_nullrenderer_x64"

cp "$REPO/target/debug/libdstjit_shim.so" "$BIN/lib64/"
cp "$REPO/target/debug/libdstjit_host.so" "$BIN/lib64/"
cp "$REPO/artifacts/libluajit-p1a.so" "$BIN/lib64/"
cp "$REPO/artifacts/liblua51ref-gcc9.so" "$BIN/lib64/"

cat > "$BIN/dstjit12-jit.json" <<JSON
{
  "lua_vm_type": "jit",
  "disable_jit_when_server": false,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$SIG",
  "sentinel_dir": "$BIN/unsafedata"
}
JSON

cat > "$BIN/dstjit12-game.json" <<JSON
{
  "lua_vm_type": "game",
  "disable_jit_when_server": true,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$SIG",
  "sentinel_dir": "$BIN/unsafedata"
}
JSON

cat > "$BIN/dstjit12-fail.json" <<JSON
{
  "lua_vm_type": "jit",
  "disable_jit_when_server": false,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$BAD_SIG",
  "sentinel_dir": "$BIN/unsafedata"
}
JSON

python3 - "$SIG" "$BAD_SIG" <<'PY'
import json, sys
src, dst = sys.argv[1], sys.argv[2]
db = json.load(open(src))
db["hotfixes"]["engine.register_debug_getsize"]["pattern"] = "de ad be ef de ad be ef"
json.dump(db, open(dst, "w"), indent=2)
PY

for c in Cluster_DSTJIT12_Jit Cluster_DSTJIT12_Sentinel Cluster_DSTJIT12_Game Cluster_DSTJIT12_Fail; do
  rm -rf "$KLEI/$c"
  cp -a "$KLEI/$BASE_CLUSTER" "$KLEI/$c"
  rm -f "$KLEI/$c/Master/server_log.txt" "$KLEI/$c/Master/server_chat_log.txt"
done

# --- runner -------------------------------------------------------------
wait_exit() {
  local pid=$1
  local n=${2:-200}
  local i
  for i in $(seq 1 "$n"); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.25
  done
  return 1
}

run_case() {
  local name=$1 cfg=$2 cluster=$3 sentinel=$4 trace=$5
  local fifo out start tg dur rc world
  rm -rf "$BIN/unsafedata"
  rm -f "$BIN/DSTJIT_master.log"
  rm -f "$KLEI/$cluster/Master/server_log.txt"
  fifo=$(mktemp -u /tmp/dstjit12-fifo.XXXXXX)
  mkfifo "$fifo"
  out="/tmp/dstjit12-$name.out"
  : > "$out"
  start=$(date +%s.%N)
  (
    cd "$BIN" || exit 1
    if [ "$sentinel" = "1" ]; then export DSTJIT_ABI_SENTINEL=1; else unset DSTJIT_ABI_SENTINEL; fi
    if [ "$trace" = "1" ]; then
      export DSTJIT_CRASH_TRACE=1
      export DSTJIT_HOTFIX_DEBUG=1
    else
      unset DSTJIT_CRASH_TRACE
      unset DSTJIT_HOTFIX_DEBUG
    fi
    if [ -f "$P4_LIB" ]; then
      export DSTJIT_LUAJIT_LIB="$P4_LIB"
    fi
    SteamAppId=322330 SteamGameId=322330 DSTJIT_CONFIG="$cfg" \
      ./dontstarve_dedicated_server_nullrenderer_x64 -console -cluster "$cluster" -shard Master
  ) < "$fifo" > "$out" 2>&1 &
  local pid=$!
  exec 3>"$fifo"
  world=0
  local i
  for i in $(seq 1 320); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    if grep -q 'World generated' "$out" 2>/dev/null \
       || grep -q 'World generated' "$KLEI/$cluster/Master/server_log.txt" 2>/dev/null; then
      world=1
      break
    fi
    sleep 0.25
  done
  tg=$(date +%s.%N)
  if [ "$world" = "1" ]; then
    sleep 2
    echo 'c_shutdown()' >&3 2>/dev/null || true
  fi
  if ! wait_exit "$pid" 160; then
    echo 'c_shutdown()' >&3 2>/dev/null || true
    sleep 2
    kill -TERM "$pid" 2>/dev/null || true
    sleep 1
    kill -KILL "$pid" 2>/dev/null || true
  fi
  wait "$pid"; rc=$?
  exec 3>&-
  rm -f "$fifo"
  dur=$(python3 -c "print(f'{$tg-$start:.2f}')")

  cp "$BIN/DSTJIT_master.log" "$OUTDIR/$name.dstjit.log" 2>/dev/null || true
  cp "$KLEI/$cluster/Master/server_log.txt" "$OUTDIR/$name.server.log" 2>/dev/null || true
  cp "$out" "$OUTDIR/$name.out" 2>/dev/null || true
  echo "CASE $name rc=$rc world=$world time_to_world=${dur}s"
}

FILTER="${DSTJIT12_CASES:-all}"
want() { [ "$FILTER" = "all" ] || [[ ",$FILTER," == *",$1,"* ]]; }
want jit && run_case jit "$BIN/dstjit12-jit.json" Cluster_DSTJIT12_Jit 0 1
want sentinel && run_case sentinel "$BIN/dstjit12-jit.json" Cluster_DSTJIT12_Sentinel 1 1
want game && run_case game "$BIN/dstjit12-game.json" Cluster_DSTJIT12_Game 0 0
want failsafe && run_case failsafe "$BIN/dstjit12-fail.json" Cluster_DSTJIT12_Fail 0 0

# --- restore ------------------------------------------------------------
if [ -e "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1" ]; then
  rm -f "$BIN/dontstarve_dedicated_server_nullrenderer_x64"
  mv "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1" \
     "$BIN/dontstarve_dedicated_server_nullrenderer_x64"
fi
rm -f "$BIN/lib64/libdstjit_shim.so" "$BIN/lib64/libdstjit_host.so" \
      "$BIN/lib64/libluajit-p1a.so" "$BIN/lib64/liblua51ref-gcc9.so"
rm -f "$BIN/dstjit12-jit.json" "$BIN/dstjit12-game.json" "$BIN/dstjit12-fail.json" \
      "$BIN/DSTJIT_master.log"
rm -rf "$BIN/unsafedata"
rm -f "$BAD_SIG"

echo "=== done; logs in $OUTDIR ==="
ls -la "$OUTDIR"
