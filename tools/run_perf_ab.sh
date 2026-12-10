#!/bin/bash
# #14 performance A/B driver: master-only game vs jit, same cluster/save/mods.
#
# Usage:
#   tools/run_perf_ab.sh                 # full 600s runs + startup trials
#   DSTJIT14_DURATION=10 tools/run_perf_ab.sh
#   DSTJIT14_CASES="game:smoke:10:0 jit:smoke:10:0" tools/run_perf_ab.sh
#
# Each case is mode:trial:duration_seconds:startup_only.
set -u

REPO="/home/jerry/orca/workspaces/DST-luaJIT-rs/arch"
BIN="/home/jerry/source/dst-server/bin64"
KLEI="/home/jerry/.klei/DoNotStarveTogether"
BASE_CLUSTER="Cluster_DSTJIT10_Base"
PERF_CLUSTER="Cluster_DSTJIT14_Perf"
OUTDIR="$REPO/artifacts/dstjit14"
SIG="$REPO/artifacts/signatures_server.json"
P4_LIB="$REPO/artifacts/libluajit-p1a-p4.so"
DURATION="${DSTJIT14_DURATION:-600}"
STARTUP_TIMEOUT="${DSTJIT14_STARTUP_TIMEOUT:-180}"
CLK_TCK="$(getconf CLK_TCK)"

mkdir -p "$OUTDIR"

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
cp "$REPO/artifacts/liblua51ref-gcc9.so" "$BIN/lib64/"

cat > "$BIN/dstjit14-game.json" <<JSON
{
  "lua_vm_type": "game",
  "disable_jit_when_server": true,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$SIG",
  "sentinel_dir": "$BIN/unsafedata"
}
JSON

cat > "$BIN/dstjit14-jit.json" <<JSON
{
  "lua_vm_type": "jit",
  "disable_jit_when_server": false,
  "fail_safe": "run_game_and_log_error",
  "log_level": "info",
  "signatures": "$SIG",
  "sentinel_dir": "$BIN/unsafedata"
}
JSON

{
  echo "nproc=$(nproc)"
  echo "clk_tck=$CLK_TCK"
  echo "duration=$DURATION"
  echo "start=$(date -Ins)"
  uptime
  ps -eo pid,pcpu,pmem,comm --sort=-pcpu | head -12
} > "$OUTDIR/env-start.txt"

# --- helpers ------------------------------------------------------------
now() { python3 -c 'import time; print(f"{time.time():.6f}")'; }

# "utime stime" in clock ticks, process-wide (all threads).
cpu_ticks() {
  python3 - "$1" <<'PY'
import sys
pid = sys.argv[1]
data = open(f"/proc/{pid}/stat").read()
rest = data[data.rfind(")") + 2 :].split()
print(rest[11], rest[12])
PY
}

fmt() { python3 -c "print(f'{$1:.6f}')"; }

run_one() {
  local mode=$1 trial=$2 duration=$3 startup_only=$4
  local run_dir="$OUTDIR/${mode}-${trial}"
  local out fifo pid start t_world startup t_cpu_start u0 s0 t_end u1 s1
  local wall cpu_user cpu_sys cpu_total cpu_wall alive rc world
  rm -rf "$run_dir"
  mkdir -p "$run_dir"

  # Recreate the dedicated cluster from the pristine base for every run.
  rm -rf "$KLEI/$PERF_CLUSTER"
  cp -a "$KLEI/$BASE_CLUSTER" "$KLEI/$PERF_CLUSTER"
  rm -f "$KLEI/$PERF_CLUSTER/Master/server_log.txt" \
        "$KLEI/$PERF_CLUSTER/Master/server_chat_log.txt"
  rm -rf "$BIN/unsafedata"
  rm -f "$BIN/DSTJIT_master.log"

  fifo=$(mktemp -u /tmp/dstjit14-fifo.XXXXXX)
  mkfifo "$fifo"
  out="$run_dir/stdout.log"
  : > "$out"
  start=$(now)
  (
    cd "$BIN" || exit 1
    DSTJIT_CONFIG="$BIN/dstjit14-${mode}.json" \
    DSTJIT_LUAJIT_LIB="$P4_LIB" \
    SteamAppId=322330 SteamGameId=322330 \
      ./dontstarve_dedicated_server_nullrenderer_x64 \
      -console -cluster "$PERF_CLUSTER" -shard Master
  ) < "$fifo" > "$out" 2>&1 &
  pid=$!
  exec 3>"$fifo"

  world=0
  local i
  for i in $(seq 1 $((STARTUP_TIMEOUT * 10))); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    if grep -q 'World generated' "$KLEI/$PERF_CLUSTER/Master/server_log.txt" 2>/dev/null \
       || grep -q 'World generated' "$out" 2>/dev/null; then
      world=1
      break
    fi
    sleep 0.1
  done
  t_world=$(now)
  startup=$(python3 -c "print(f'{$t_world-$start:.6f}')")

  if [ "$world" -ne 1 ]; then
    echo "$mode,$trial,$startup,0,0,0,0,0,0,0,nan,$pid" >> "$OUTDIR/perf.csv"
    echo "shutdown" >&3 2>/dev/null || true
    sleep 1
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    exec 3>&-
    rm -f "$fifo"
    cp "$BIN/DSTJIT_master.log" "$run_dir/dstjit.log" 2>/dev/null || true
    cp "$KLEI/$PERF_CLUSTER/Master/server_log.txt" "$run_dir/server.log" 2>/dev/null || true
    echo "CASE $mode/$trial FAILED: no World generated (startup=${startup}s)"
    return 1
  fi

  t_cpu_start=$(now)
  read -r u0 s0 <<< "$(cpu_ticks "$pid")"
  alive=1

  if [ "$startup_only" = "1" ]; then
    t_end=$(now)
    read -r u1 s1 <<< "$(cpu_ticks "$pid")"
    wall=$(python3 -c "print(f'{$t_end-$t_cpu_start:.6f}')")
  else
    local end_target
    end_target=$(python3 -c "print(f'{$t_world+$duration:.6f}')")
    while :; do
      local n
      n=$(now)
      if python3 -c "exit(0 if $n >= $end_target else 1)"; then break; fi
      if ! kill -0 "$pid" 2>/dev/null; then alive=0; break; fi
      sleep 1
    done
    t_end=$(now)
    if kill -0 "$pid" 2>/dev/null; then
      read -r u1 s1 <<< "$(cpu_ticks "$pid")"
    else
      u1=$u0
      s1=$s0
    fi
    wall=$(python3 -c "print(f'{$t_end-$t_cpu_start:.6f}')")
  fi

  cpu_user=$(python3 -c "print(f'{($u1-$u0)/$CLK_TCK:.6f}')")
  cpu_sys=$(python3 -c "print(f'{($s1-$s0)/$CLK_TCK:.6f}')")
  cpu_total=$(python3 -c "print(f'{($u1-$u0+$s1-$s0)/$CLK_TCK:.6f}')")
  cpu_wall=$(python3 -c "print(f'{($u1-$u0+$s1-$s0)/$CLK_TCK/$wall:.6f}')")

  # Graceful shutdown.
  echo 'c_shutdown()' >&3 2>/dev/null || true
  local k
  for k in $(seq 1 120); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.5
  done
  if kill -0 "$pid" 2>/dev/null; then
    kill -TERM "$pid" 2>/dev/null || true
    sleep 2
    kill -KILL "$pid" 2>/dev/null || true
  fi
  wait "$pid"; rc=$?
  exec 3>&-
  rm -f "$fifo"

  echo "$mode,$trial,$startup,$wall,$cpu_user,$cpu_sys,$cpu_total,$cpu_wall,$alive,$rc,$world" \
    >> "$OUTDIR/perf.csv"
  cp "$BIN/DSTJIT_master.log" "$run_dir/dstjit.log" 2>/dev/null || true
  cp "$KLEI/$PERF_CLUSTER/Master/server_log.txt" "$run_dir/server.log" 2>/dev/null || true
  cp "$out" "$run_dir/stdout.log" 2>/dev/null || true
  echo "CASE $mode/$trial startup=${startup}s wall=${wall}s cpu=${cpu_total}s cpu/wall=${cpu_wall} alive=${alive} rc=${rc}"
}

# --- cases --------------------------------------------------------------
CASES="${DSTJIT14_CASES:-}"
if [ -z "$CASES" ]; then
  CASES="game:1:${DURATION}:0 jit:1:${DURATION}:0 game:2:${DURATION}:0 jit:2:${DURATION}:0 game:startup:0:1 jit:startup:0:1"
fi

printf 'mode,trial,startup_s,wall_s,cpu_user_s,cpu_sys_s,cpu_total_s,cpu_wall,alive,rc,world\n' > "$OUTDIR/perf.csv"
for spec in $CASES; do
  IFS=':' read -r mode trial duration startup_only <<< "$spec"
  if ! run_one "$mode" "$trial" "$duration" "$startup_only"; then
    echo "benchmark stopped at failed case $spec" >&2
    break
  fi
done

{
  echo "end=$(date -Ins)"
  uptime
  ps -eo pid,pcpu,pmem,comm --sort=-pcpu | head -12
} > "$OUTDIR/env-end.txt"

# --- restore ------------------------------------------------------------
if [ -e "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1" ]; then
  rm -f "$BIN/dontstarve_dedicated_server_nullrenderer_x64"
  mv "$BIN/dontstarve_dedicated_server_nullrenderer_x64_1" \
     "$BIN/dontstarve_dedicated_server_nullrenderer_x64"
fi
rm -f "$BIN/lib64/libdstjit_shim.so" "$BIN/lib64/libdstjit_host.so" \
      "$BIN/lib64/liblua51ref-gcc9.so"
rm -f "$BIN/dstjit14-game.json" "$BIN/dstjit14-jit.json" "$BIN/DSTJIT_master.log"
rm -rf "$BIN/unsafedata" "$KLEI/$PERF_CLUSTER"

echo "=== done; csv: $OUTDIR/perf.csv ==="
cat "$OUTDIR/perf.csv"
