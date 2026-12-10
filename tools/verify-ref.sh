#!/usr/bin/env bash
# Acceptance checks for the reference module and its function table.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LIB="$ROOT/artifacts/liblua51ref.so"
JSON="$ROOT/artifacts/ref-functions.json"
EXPORT="$ROOT/build/refexport"

fail() { echo "FAIL: $*" >&2; exit 1; }

file "$LIB" | grep -q 'ELF 64-bit LSB shared object, x86-64' \
  || fail "not an ELF64 x86-64 shared object"
readelf -S "$LIB" | grep -q '\.symtab' || fail "missing .symtab"
nm -D --defined-only "$LIB" | grep -q ' T lua_gettop$' || fail "missing lua_gettop"
nm -D --defined-only "$LIB" | grep -q ' T luaL_argerror$' || fail "missing luaL_argerror"
# Klei/DST extensions from the 104-API list must be present.
for sym in luaL_checkboolean luaL_optboolean lua_string_dump lua_settimeslice \
           lua_getexecutionerror lua_setexecutionerror lua_clearexecutionerror; do
  nm -D --defined-only "$LIB" | grep -q " T $sym\$" || fail "missing $sym"
done

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
compiler="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["compiler"])' "$JSON")"
"$EXPORT" "$LIB" "$tmp" --lua-version "Lua 5.1.5" --compiler "$compiler" 2>/dev/null
cmp -s "$JSON" "$tmp" || fail "export is not byte-for-byte idempotent"

python3 - "$JSON" <<'PY'
import json, sys
j = json.load(open(sys.argv[1]))
assert j["lua_version"].startswith("Lua 5.1."), j["lua_version"]
funcs = j["functions"]
assert len(funcs) >= 100, len(funcs)
for f in funcs:
    assert set(("name", "start", "end", "size", "strings", "callees")) <= set(f), f
    assert int(f["start"], 16) + f["size"] == int(f["end"], 16), f
by = {f["name"]: f for f in funcs}
gt = by["lua_gettop"]
assert gt["size"] <= 32, gt
ar = by["luaL_argerror"]
assert "bad argument #%d (%s)" in ar["strings"], ar["strings"]
print("OK: %d functions, lua_gettop %d B, luaL_argerror strings ok"
      % (len(funcs), gt["size"]))

# Optional cross-check against the 104-API clue list, if this worktree has it.
import os
clue_path = os.path.join(os.path.dirname(os.path.dirname(
    os.path.abspath(sys.argv[1]))), "docs", "clues_server.json")
if os.path.exists(clue_path):
    clues = json.load(open(clue_path))["apis"]
    missing = sorted(set(clues) - {f["name"] for f in funcs})
    known_absent = {"lua_getfuncchunkname", "lua_setfuncchunkname"}
    assert set(missing) <= known_absent, missing
    print("OK: %d/%d clue APIs covered; absent from source: %s"
          % (len(clues) - len(missing), len(clues), missing))
PY

echo "OK: ELF64 + .symtab + exported symbols"
