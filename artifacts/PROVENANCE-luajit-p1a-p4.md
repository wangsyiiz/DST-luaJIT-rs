# P4: raised LuaJIT upvalue limit (P1a + P4 build)

Base source is the official LuaJIT v2.1 tarball documented in
`PROVENANCE-luajit.md`:

```
sha256 9d01c03b8af338080f7200239e7fa4d42a69a92c16c78e8d10b3fdbe856a622e
/tmp/luajit-v2.1.tar.gz (1103579 bytes)
```

## Patches and build

| field | value |
|---|---|
| P4 patch | `patches/p4-raise-upvalue-limit.patch` |
| P4 patch sha256 | `965a154023f8f55d201a0d584594019bec5ee9d21de1da2e86e03c4a65980ea0` |
| P1a patch | `patches/p1a-puc-dump-bridge.patch` |
| P1a patch sha256 | `069f728250ca31257b5b1b2ee2b78c9ac7e063fe1f8f15c7f949641ceb075699` |
| build | `tools/build-luajit.sh --with-patches p1a,p4` |

`--with-patches` takes a fixed comma-separated list applied left to right.
The P1a and P4 hunks are in disjoint regions; applying `p4,p1a` as well as
`p1a,p4` was verified to produce an identical source tree.

Compiler: `gcc (GCC) 16.2.1 20261029 (Red Hat 16.2.1-3)`.
`SOURCE_DATE_EPOCH=0`, `CCDEBUG=-g`, `TARGET_STRIP=@:`.
Two clean builds produced the same sha256.

## Artifact

| file | bytes | sha256 |
|---|---:|---|
| `artifacts/libluajit-p1a-p4.so` | 3337776 | `f62e27a8e65f75ccc36abb58092363ce3fe87cbb1f0411503252cdd4170905c9` |

`.symtab` and `.debug_info` are present. `lua_ds_set_puc_dump` and
`lua_ds_clear_puc_sources` are exported from the combined library.

## What changed

| file | change |
|---|---|
| `src/lj_def.h` | `LJ_MAX_UPVAL` 60 -> 200; add `LJ_MAX_UPVAL_JIT 127` |
| `src/lj_parse.c` | `fs_fixup_uv1`: set `PROTO_NOJIT` when `nuv > LJ_MAX_UPVAL_JIT` |
| `src/lj_bcread.c` | `bcread_uv`: set `PROTO_NOJIT` when `sizeuv > LJ_MAX_UPVAL_JIT` |
| `src/lj_record.c` | `rec_upvalue`: abort the trace if the index reaches `LJ_MAX_UPVAL_JIT`, even after an explicit `jit.on(func)` |

No `vendor/` file is modified; the build script re-extracts the pristine
tarball before applying patches.

## Storage width: still 8-bit

The limit is raised inside the existing 8-bit representation; no Proto layout
or bytecode-format change is needed for 200:

- `FuncState.nuv` is `uint8_t` (`lj_parse.c`), and `pt->sizeuv` is `uint8_t`
  (`GCproto.sizeuv`).
- The bytecode dump header writes `pt->sizeuv` as one byte and `bcread_proto`
  reads one byte.
- `GCfuncL.nupvalues` is `uint8_t`.
- `BC_UGET` carries the upvalue index in its 16-bit D operand, but
  `BC_USETV/BC_USETS/BC_USETN/BC_USETP` carry it in the 8-bit A operand
  (`BCMAX_A = 0xff`).
- `proto_uv` entries are `uint16_t`: local slots use `PROTO_UV_LOCAL|slot`,
  parent upvalues use `LJ_MAX_VSTACK + uvidx`.

Consequences and failure surface:

- 200 is safe for all of the above. 255 would also fit, but 200 leaves margin
  and matches the acceptance target.
- If a build needs more than 255, it will break first at `fs->nuv = nuv + 1`
  and `pt->sizeuv = fs->nuv` (both `uint8_t`), at the one-byte bytecode header,
  at `GCfuncL.nupvalues`, and/or by masking the A operand of the USET family.
  `LJ_MAX_VSTACK + uvidx` also overflows `uint16_t` if the upvalue count is
  allowed to reach 256.
- `io.lines` uses `LJ_MAX_UPVAL` as its file-handle/closure-upvalue cap, so it
  rises from 60 to 200 as a side effect; C-closure upvalue count is `uint8_t`.
- The parser's `uvmap`/`uvtmp` arrays grow to 200 entries; `LJ_MAX_VSTACK`
  drops from 65476 to 65336.

## JIT boundary

`lj_record.c` encodes an upvalue reference as `uv = (uv << 8) | hash8` and
emits it in the 16-bit `IRRef1` operand. Operands >= `REF_BIAS` (0x8000) are
IR references, not literals, so the upvalue index must stay below 128.
Extending that encoding would require widening/changing the IR operand or
dropping hash bits; this patch does not do that.

Instead, protos with more than `LJ_MAX_UPVAL_JIT` (127) upvalues are marked
`PROTO_NOJIT` at both parse and bytecode-load time. They execute in the
interpreter, and a trace that enters one aborts with `CJITOFF`. A 73-upvalue
function still JIT-compiles (verified by trace growth); a 200-upvalue function
does not (verified by zero new traces) while producing identical results.

The real `/tmp/dstscripts/scripts/components/weather.lua` has 56 protos and a
maximum of **73 upvalues** at line 879, so weather stays below the JIT cutoff
and remains JIT-compiled.

## Tests

`python3 tools/p4-test.py` (ctypes, combined artifact) reports 6 PASS:

- 200 upvalues: `loadstring` succeeds, executes, `jit.util.funcinfo.upvalues == 200`;
- 200 upvalues: no new JIT traces (interpreter fallback);
- 73 upvalues: new traces appear (JIT stays active);
- 60 upvalues: old result unchanged;
- 201 upvalues: rejected with `more than 200 upvalues`;
- `jit.status()` is on.

Additional manual evidence:

- `/tmp/ljbase` (pristine v2.1) rejects the 200-upvalue source with
  `more than 60 upvalues`; the P4 build accepts it.
- 200-upvalue bytecode compiled with P4 (`luajit -b`) loads and executes with
  the P4 runtime (`sizeuv == 200`).
- The P1a bridge test suite passes against `libluajit-p1a-p4.so`
  (unregistered/host-failure/clear/per-state cases).
- 13 of 16 PUC Lua 5.1 sample scripts run clean under the P4 build. The three
  failures (`sieve.lua` needs `math.mod`, `readonly.lua` global-redefinition
  semantics, `trace-globals.lua` PUC trace formatting) fail identically under
  pristine LuaJIT v2.1 and are unrelated to P4.

The upstream LuaJIT test suite cannot be run: the official v2.1 release tarball
does not ship a `test/` directory (only `src/jit` Lua tooling). The PUC 5.1
sample scripts above were used as the available Lua regression suite instead.

## Known boundary not covered here

P1a's host-side dump bridge still compiles with the PUC 5.1 reference library,
whose `LUAI_MAXUPVALUES` is 60. P4 fixes the LuaJIT parser/runtime limit; it
does not raise the PUC reference library's limit, so `string.dump` of a
>60-upvalue function through the P1b host is still limited by PUC. That is a
separate bridge concern from this patch.
