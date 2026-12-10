#!/usr/bin/env bash
# Idempotency + acceptance checks for the short-body prototype.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"

fail() { echo "FAIL: $*" >&2; exit 1; }

REF_JSON="$ROOT/artifacts/ref-functions-gcc9.json"
REF_SO="$ROOT/artifacts/liblua51ref-gcc9.so"

[ -s "$REF_SO" ] || fail "missing artifacts/liblua51ref-gcc9.so"
[ -s "$REF_JSON" ] || fail "missing artifacts/ref-functions-gcc9.json"

tmp1="$(mktemp -d)"
tmp2="$(mktemp -d)"
tmp3="$(mktemp -d)"
trap 'rm -rf "$tmp1" "$tmp2" "$tmp3"' EXIT

python3 "$HERE/shortbody.py" --ref-json "$REF_JSON" --ref-so "$REF_SO" \
  --out-dir "$tmp1" >/dev/null
python3 "$HERE/shortbody.py" --ref-json "$REF_JSON" --ref-so "$REF_SO" \
  --out-dir "$tmp2" >/dev/null
cmp -s "$tmp1/shortbody-report.md" "$tmp2/shortbody-report.md" \
  || fail "report is not idempotent"
cmp -s "$tmp1/shortbody-result.json" "$tmp2/shortbody-result.json" \
  || fail "result JSON is not idempotent"
cmp -s "$tmp1/shortbody-report.md" "$HERE/shortbody-report.md" \
  || fail "checked-in report is stale"
cmp -s "$tmp1/shortbody-result.json" "$HERE/shortbody-result.json" \
  || fail "checked-in result JSON is stale"

python3 "$HERE/shortbody.py" --ref-json "$REF_JSON" --ref-so "$REF_SO" \
  --accept-size-equal --out-dir "$tmp3" >/dev/null
cmp -s "$tmp3/shortbody-report.md" "$HERE/override-size-equal/shortbody-report.md" \
  || fail "checked-in override report is stale"
cmp -s "$tmp3/shortbody-result.json" "$HERE/override-size-equal/shortbody-result.json" \
  || fail "checked-in override result JSON is stale"

python3 - "$HERE/shortbody-result.json" <<'PY'
import json, sys
j = json.load(open(sys.argv[1]))
s = j["summary"]
assert j["reference"]["comment"].startswith("GCC: (Ubuntu 9.4.0"), j["reference"]["comment"]
assert j["target"]["comment"].startswith("GCC: (Ubuntu 9.4.0"), j["target"]["comment"]
assert s["total_apis"] == 104
assert s["resolved"] >= 79, s["resolved"]
assert s["c2_total"] == 31 and s["c2_resolved"] >= 24, s
assert s["regressions_passed"] >= 6, s
for n in ("lua_gettop", "lua_close", "lua_gc", "lua_pushnil"):
    assert s["required"][n]["resolved"], (n, s["required"][n])
for r in j["regressions"]:
    if r["resolved_rva"] is not None:
        assert r["resolved_rva"] == r["expected_rva"], r
for r in j["results"]:
    if r["resolved"]:
        # Only the Lua cluster is expected; all source patterns start at entry.
        assert 0x420000 <= r["rva"] < 0x440000, r
        assert r["pattern_offset"] == 0, r
print("OK: %d/%d clues, C2 %d/31, regressions %d/%d, all probes resolved"
      % (s["resolved"], s["total_apis"], s["c2_resolved"],
         s["regressions_passed"], s["regressions_total"]))
PY

python3 - "$HERE/override-size-equal/shortbody-result.json" <<'PY'
import json, sys
j = json.load(open(sys.argv[1]))
s = j["summary"]
assert j["options"]["accept_size_equal"] is True
assert s["resolved"] >= 83, s
assert s["c2_resolved"] >= 27, s
for r in j["results"]:
    if r["resolved"]:
        assert 0x410000 <= r["rva"] < 0x440000, r
print("OK: size-equal override C2 %d/31, resolved %d/104"
      % (s["c2_resolved"], s["resolved"]))
PY

# The algorithm file must not contain target RVAs (expected RVAs live only in
# expected_regressions.json, which is read-only input to the scorer).
if grep -nE '0x4[0-9a-f]{5}' "$HERE/shortbody.py" >/dev/null; then
  fail "shortbody.py contains a hardcoded target RVA"
fi

echo "OK: idempotent and acceptance thresholds met"
