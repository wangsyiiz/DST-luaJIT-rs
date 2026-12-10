# `scan_by_short_body` prototype

Independent prototype of the upstream short-body channel
(`Signature.cpp` `scan_by_short_body`, ~lines 814-985). It answers one
question: **can whole-body byte matching identify the 31 C2 accessors?**

The sole reference is now `artifacts/liblua51ref-gcc9.so` +
`artifacts/ref-functions-gcc9.json`, built from the **official lua.org 5.1.5
tarball** with **Ubuntu GCC 9.4.0** (the target binary's `.comment`).
Provenance and hashes: `artifacts/PROVENANCE.md`.

## Result with the official reference

| metric | result |
|---|---|
| 104 clue APIs resolved | **80 / 104** |
| C2 (pure accessors) resolved | **24 / 31** |
| regressions same RVA | **6 / 7** |
| `lua_gettop` | 0x420140 |
| `lua_close` | 0x429cb0 |
| `lua_gc` | 0x421370 |
| `lua_pushnil` | 0x420840 |

Every resolved match has `pattern_offset == 0` and lies in the target Lua
cluster, i.e. the reference function start coincides with the target FDE entry.

The regression table uses the seven expected RVAs explicitly listed in the
dispatch (`lua_settop`, `lua_pcall`, `lua_newstate`, `luaH_next`,
`luaL_argerror`, `luaG_typeerror`, `luaopen_base`); the remaining 13 of the
"20 known" were not supplied, so they are not scored here.

## Why this is 80/24/6, not the earlier 82/25/6

The previous GCC 9.4 run was built from the Klei-patched tree that used to sit
in `vendor/`, while this one uses official lua.org 5.1.5. Comparing all 104
results, the **only** differences are the two Klei-only APIs:

| name | tier | patched source | official source | reason |
|---|---|---|---|---|
| `luaL_checkboolean` | B | resolved | absent | not in stock 5.1.5 |
| `luaL_optboolean` | C2 | resolved | absent | not in stock 5.1.5 |

All other 102 names have identical status and, where resolved, identical RVA.
The regression result stays 6/7. This is the expected source difference, not a
compiler/flag difference.

| reference | 104 coverage | C2 | regressions |
|---|---:|---:|---:|
| old GCC 16 + patched source (deprecated) | 19/104 | 10/31 | 0/7 |
| old GCC 9.4 + patched source (historical) | 82/104 | 25/31 | 6/7 |
| **official GCC 9.4 (current)** | **80/104** | **24/31** | **6/7** |
| official GCC 9.4 + size-equal override | 85/104 | 27/31 | 6/7 |

## The one regression miss

`lua_settop` (expected 0x420160) gets 0 hits. The target function is 88 B and
reloads `L->base`/`L->top` inside the loop, while GCC 9.4 `-O2` emits a 72 B
loop that keeps them in registers. No candidate (whole, signatures, prefix)
hits. This is a target-source/optimization difference specific to that
function; a flag sweep over GCC 9.4 (~745 combinations) did not reproduce the
88 B body.

## The leaf-ratio asymmetry (3 recoverable C2 misses)

Upstream uses `leaf = size` when the source function is <= 256 B, but
`target_leaf = function_leaf_size(128)` (first RET) on the target side. A
target function with an early RET therefore gets a much smaller `target_leaf`
and can fail the 0.4..2.5 ratio even when the match is exact:

| C2 name | candidate RVA | source size | target FDE size | source first-RET | target leaf | ratio |
|---|---|---:|---:|---:|---:|---:|
| `lua_dump` | 0x421320 | 55 | 55 | 20 | 20 | 0.36 |
| `lua_checkstack` | 0x41ffc0 | 157 | 157 | 58 | 58 | 0.37 |
| `luaL_getmetafield` | 0x42eb30 | 138 | 138 | 34 | 34 | 0.25 |

`--accept-size-equal` (experimental, off by default) accepts when
`|FDE| == |source function|`; it recovers these three plus
`luaL_checknumber` and `lua_resume`, reaching **85/104, C2 27/31**. Outputs are
in `override-size-equal/`. Remaining C2 misses after the override (4):
`luaL_optboolean` (absent from stock source), `lua_isstring` (0 hits),
`lua_newthread` (0 hits), `lua_settop` (0 hits).

## Algorithm implemented

For a reference function with `[start, end)`:

```
leaf = size <= 256 ? size : function_leaf_size(128)   # first RET/external JMP
1) exact leaf bytes (no wildcards)
2) create_signature(leaf), then {32,24,16,12} truncations:
   wildcard RIP-relative displacement, relative-branch immediate,
   and module-address MOV immediate; trim edge wildcards
3) raw prefix stopping before the first call/jmp/RIP-ref/MOV-imm, >= 8 bytes
```

Training validation: every hit in the reference `.text` must be contained in
the original function. Target validation:

```
hits -> containing .eh_frame FDE entry
1 entry   -> accept
N entries -> unique closest target leaf, |diff| <= 32
finally   -> 0.4 <= target_leaf/source_leaf <= 2.5
pattern_offset = entry - raw_match   # always 0 in the matched run
```

`target_leaf` is computed with the same first-RET/external-JMP rule against
target FDE extents (capped at 128 B).

## Fidelity notes / gaps vs upstream

- `.eh_frame`/`.eh_frame_hdr` are parsed with a stdlib-only ELF reader;
  12,203 FDEs are enumerated from the target.
- Upstream also takes a `limit_address` (`targetLuaModuleBase`) and skips
  entries already claimed by `known_functions`. This prototype scans the whole
  `.text`; `--limit-rva` is available but unused here. With the official GCC
  9.4 reference every accepted entry is already inside the Lua cluster, so the
  omission does not cause false positives in this run.
- The "unique fixed mid-body needle" step after `scan_by_short_body` was not
  implemented; the dispatch scoped three candidate classes.
- No Capstone: objdump supplies instruction bytes/operands. `create_signature`
  is instruction-aligned and wildcard positions are derived from encoding
  offsets (RIP disp located by value, 703/721 unique in the reference text;
  the rest fall back to the trailing 4 bytes).

## Files

- `shortbody.py` — implementation (stdlib + objdump).
- `expected_regressions.json` — the 7 dispatch expected RVAs, used only for
  scoring, never for resolution.
- `shortbody-report.md`, `shortbody-result.json` — primary output for the
  official reference; per-candidate outcomes and failure reasons.
- `override-size-equal/` — experimental `--accept-size-equal` run.
- `build-ref-gcc9.sh` — verifies the tarball hashes, extracts the official
  source into `vendor/lua-5.1.5`, fetches Ubuntu 20.04 GCC 9.4 packages
  (network), and builds `artifacts/liblua51ref-gcc9.so` +
  `artifacts/ref-functions-gcc9.json`.
- `verify.sh` — runs twice, checks byte idempotency, thresholds, probes, and
  that no target RVA is hardcoded in the algorithm.
- `SHA256SUMS` — hashes of all prototype files.

Old reference artifacts are in `artifacts/deprecated/` and are not referenced
by this tool.

## Run

```sh
python3 tools/shortbody/shortbody.py --out-dir tools/shortbody
tools/shortbody/verify.sh
```

The output is deterministic: no timestamps, sorted names, sorted JSON keys;
the reference build sets `SOURCE_DATE_EPOCH=0` and is byte-reproducible.
