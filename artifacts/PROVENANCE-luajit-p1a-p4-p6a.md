# P6a: reader first-EOF retry (P1a + P4 + P6a build)

Base source is the official LuaJIT v2.1 tarball documented in
`PROVENANCE-luajit.md`.

## Patches and build

| field | value |
|---|---|
| P6a patch | `patches/p6a-load-eof-retry.patch` |
| P6a patch sha256 | `95be6004ea56a26155bc820b9e6274b7851a50e4aacd43edf0baca07a64ac7ae` |
| P1a patch sha256 | `069f728250ca31257b5b1b2ee2b78c9ac7e063fe1f8f15c7f949641ceb075699` |
| P4 patch sha256 | `965a154023f8f55d201a0d584594019bec5ee9d21de1da2e86e03c4a65980ea0` |
| build | `tools/build-luajit.sh --with-patches p1a,p4,p6a` |

`--with-patches` takes a fixed comma-separated list applied left to right.
The build script now treats a silently skipped patch as fatal and retries a
context conflict with `git apply -C0` (P3 and P1a both append to the end of
`global_State`).

Compiler: `gcc (GCC) 16.2.1 20261029 (Red Hat 16.2.1-3)`.
`SOURCE_DATE_EPOCH=0`, `CCDEBUG=-g`, `TARGET_STRIP=@:`.
Two clean builds produced the same sha256.

## Artifact

| file | bytes | sha256 |
|---|---:|---|
| `artifacts/libluajit-p1a-p4-p6a.so` | 3338592 | `8dfb21e17f1204aaed0f1b64d127c56551a66abef6b6a17bb5f6917fa672b42d` |

`.symtab` and `.debug_info` are present. `lua_ds_set_puc_dump` and
`lua_ds_clear_puc_sources` remain exported, so the P1a bridge stays available
alongside P4 and P6a. (P3 is not part of this artifact; its
`lua_ds_allow_lj_bytecode` export only appears in builds that include P3.)

## What changed

| file | change |
|---|---|
| `src/lj_lex.h` | three `LexState` bytes: `ds_eof_retry`, `ds_eof_seen`, `ds_reader_fed` |
| `src/lj_lex.c` | `lex_more`: retry the reader once when the first fill is EOF and no data was delivered yet; `lj_lex_setup`: reset the per-chunk retry flags |
| `src/lj_load.c` | `lua_load`/`lua_loadx` opt in to the retry; `luaL_loadbufferx`/`luaL_loadfilex` keep stock one-call semantics |

No `vendor/` file is modified; the build script copies the pristine tree and
applies patches to the copy.

## Behaviour

PUC Lua 5.1 calls a reader twice when the first fill is EOF: `f_parser()`
probes for the bytecode signature with `luaZ_lookahead()`, and `luaZ_fill()`
does not record EOF, so the lexer's first fill calls the reader again. LuaJIT
merged both reads into one call. P6a restores the PUC call sequence with one
retry, only for user-supplied readers.

Measured with `python3 tools/p6a-test.py`:

| reader shape | stock LuaJIT | combined build | PUC 5.1.5 |
|---|---|---|---|
| EOF, then `return 42` | 1 call, empty chunk | 3 calls, value 42 | 3 calls, value 42 |
| EOF, then EOF | 1 call, empty chunk | 2 calls, empty chunk | 2 calls, empty chunk |
| full source in one buffer | 2 calls, value 42 | 2 calls, value 42 | 2 calls, value 42 |
| source in two buffers | 3 calls, value 42 | 3 calls, value 42 | 3 calls, value 42 |

The retry is the second call in the first row; the third call is the usual
terminal EOF read after the second call delivered source. The all-EOF row is
the "PUC calls the reader twice" shape documented upstream.

## Tests

`python3 tools/p6a-test.py`: 9 PASS.

`tools/p1a-test.py`, `tools/p3-test.py` and `tools/p4-test.py`: all green.
The P1a and P4 suites also pass when pointed at
`artifacts/libluajit-p1a-p4-p6a.so` via `LUAJIT_TEST_LIB`, proving the
combined library keeps the earlier patches. `tools/luajit-smoke.py` is OK and
`cargo test --workspace` is green.
