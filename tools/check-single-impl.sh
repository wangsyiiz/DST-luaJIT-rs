#!/usr/bin/env bash
# 守护：CLI 已有能力在 serve 里只能复用唯一实现。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/crates/dstjit-cli/src"

if [ ! -d "$SRC" ]; then
  echo "check-single-impl: missing $SRC" >&2
  exit 1
fi

# serve 不允许再直接 spawn 专服：启停必须起 `dstjit run` 子进程。
if grep -RIn --include='*.rs' -E 'run::spawn_shard|SpawnShardOptions' "$SRC/serve" >/dev/null 2>&1; then
  echo "check-single-impl: serve must invoke the dstjit run subprocess, not run::spawn_shard" >&2
  grep -RIn --include='*.rs' -E 'run::spawn_shard|SpawnShardOptions' "$SRC/serve" >&2
  exit 1
fi

# serve 里的 Command::new 只能指向 dstjit 自身（如 serve/process.rs 的 `dstjit run`），
# 不得指向服务器入口。
bad_entry_cmd="$(grep -RIn --include='*.rs' 'Command::new' "$SRC/serve" | grep -i 'entry' || true)"
if [ -n "$bad_entry_cmd" ]; then
  echo "check-single-impl: serve must not spawn the server entry directly" >&2
  printf '%s\n' "$bad_entry_cmd" >&2
  exit 1
fi

# 指向 entry 的 Command::new 只能有一处，且必须在 run.rs。
hits="$(grep -RIn --include='*.rs' 'Command::new' "$SRC" | grep -E 'entry' || true)"
count="$(printf '%s\n' "$hits" | grep -c . || true)"
if [ "$count" -ne 1 ]; then
  echo "check-single-impl: expected exactly one server-binary Command::new, found $count" >&2
  printf '%s\n' "$hits" >&2
  exit 1
fi
case "$hits" in
  "$SRC/run.rs:"*) ;;
  *)
    echo "check-single-impl: the single Command::new must live in run.rs" >&2
    printf '%s\n' "$hits" >&2
    exit 1
    ;;
esac

echo "check-single-impl: OK (spawn)"

# libc::kill 只允许在 run.rs。
bad_kill="$(grep -RIn --include='*.rs' 'libc::kill' "$SRC" | grep -v '/run.rs:' || true)"
if [ -n "$bad_kill" ]; then
  echo "check-single-impl: libc::kill outside run.rs" >&2
  printf '%s\n' "$bad_kill" >&2
  exit 1
fi

# 读日志等 marker 的轮询（read_new_lines）只允许 run.rs / cmd.rs。
bad_poll="$(grep -RIn --include='*.rs' 'read_new_lines' "$SRC" | grep -vE '/(run|cmd)\.rs:' || true)"
if [ -n "$bad_poll" ]; then
  echo "check-single-impl: log polling outside cmd.rs/run.rs" >&2
  printf '%s\n' "$bad_poll" >&2
  exit 1
fi

# serve 不得直接调用 crate 内的写入/FIFO 能力：必须走 dstjit CLI 子进程。
for symbol in update_setup remove_override write_override send_line wait_marker wait_response; do
  hits="$(grep -RIn --include='*.rs' -E "\\b${symbol}\\b" "$SRC/serve" || true)"
  if [ -n "$hits" ]; then
    echo "check-single-impl: serve must invoke dstjit CLI, not ${symbol}" >&2
    printf '%s\n' "$hits" >&2
    exit 1
  fi
done

# dstjit.json 键名清单只允许在 dstjit-host config；serve 不得再写死键名。
CONFIG_API="$SRC/serve/config_api.rs"
for key in steamcmd server_dir saves_root lua_vm_type disable_jit_when_server \
  disable_game_scripts_zip fail_safe log_level signatures sentinel_dir relocations; do
  if grep -n "\"$key\"" "$CONFIG_API" >/dev/null 2>&1; then
    echo "check-single-impl: dstjit.json key \"$key\" duplicated in serve/config_api.rs" >&2
    grep -n "\"$key\"" "$CONFIG_API" >&2
    exit 1
  fi
done

# cluster.ini/server.ini 的这三个键名只允许出现在 cluster.rs 与 serve/ini.rs。
bad_ini_keys="$(grep -RIn --include='*.rs' -E '"(cluster_name|max_players|master_port)"' "$SRC" \
  | grep -vE '/(cluster|ini)\.rs:' || true)"
if [ -n "$bad_ini_keys" ]; then
  echo "check-single-impl: cluster.ini/server.ini keys outside cluster.rs/serve/ini.rs" >&2
  printf '%s\n' "$bad_ini_keys" >&2
  exit 1
fi

echo "check-single-impl: OK (all rules)"
