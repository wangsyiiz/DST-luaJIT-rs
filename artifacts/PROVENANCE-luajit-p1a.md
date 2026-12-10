# P1a patch: source recording + PUC dump host bridge

Base source is the official LuaJIT v2.1 tarball documented in
`PROVENANCE-luajit.md` (`sha256
9d01c03b8af338080f7200239e7fa4d42a69a92c16c78e8d10b3fdbe856a622e`).

## Patch

| field | value |
|---|---|
| patch | `patches/p1a-puc-dump-bridge.patch` |
| patch sha256 | `069f728250ca31257b5b1b2ee2b78c9ac7e063fe1f8f15c7f949641ceb075699` |
| base tree | pristine `vendor/luajit-2.1` (build script re-extracts it from the tarball) |

`tools/build-luajit.sh --with-patches p1a` applies the patch to
`build/luajit-p1a-src`; `vendor/luajit-2.1` is not modified.

Design:

- Every text chunk read by `lua_loadx` is teed into an `SBuf` in `LexState`.
  After a successful parse, the exact bytes and chunkname are copied into a
  per-`global_State` chunk store; `GCproto.ds_chunkid` identifies the chunk.
- `firstline`, `numparams`, `is_vararg` (`PROTO_VARARG`) and `nups`
  (`sizeuv`) come from the proto.
- `string.dump` no longer calls `lj_bcwrite`. It calls the registered host
  slot with `lua_ds_puc_dump_request` and pushes the host bytes verbatim.
- With no slot: `PUC 5.1 string.dump failed: bridge unavailable`.
  With a slot but cleared/missing source:
  `PUC 5.1 string.dump failed: source unavailable (cleared)`.
  A non-zero host result:
  `PUC 5.1 string.dump failed: host callback error`.
- `lua_ds_clear_puc_sources` and `jit.puc_dump_clear()` free all recorded
  source/name buffers; chunk ids are never reused (monotonic), so old protos
  cannot accidentally bind to a new chunk.
- Slot pointer, user data and source store live in `global_State` (per VM /
  lua_State universe). `lua_close` frees the store.

## Build

```
$ tools/build-luajit.sh --with-patches p1a
make -C build/luajit-p1a-src/src BUILDMODE=shared -j$(nproc) \
  CFLAGS="-O2 -g -fPIC" CCDEBUG=-g TARGET_STRIP=@:
```

Compiler: `gcc (GCC) 16.2.1 20261029 (Red Hat 16.2.1-3)`.
`CCDEBUG=-g TARGET_STRIP=@:` prevent the stock Makefile from stripping.
`SOURCE_DATE_EPOCH=0`; two clean P1a builds were byte-identical.

## Artifact

| file | bytes | sha256 |
|---|---:|---|
| `artifacts/libluajit-p1a.so` | 3337528 | `da57017b69746c6f3b80479f0ed7176974d7077ac6fe662fe5824e61015f802a` |

Not stripped; `.symtab` present; 145 exported `lua_/luaL_/luaopen_` symbols
(the two new APIs are `lua_ds_set_puc_dump` and
`lua_ds_clear_puc_sources`). `jit.puc_dump_clear` is registered in the `jit`
table.

## Behavior tests (`tools/p1a-test.py`)

All pass:

- unregistered slot: `string.dump(f)` raises `bridge unavailable`, no LuaJIT
  bytecode is returned;
- fake slot called once with exact source text, chunkname, and metadata
  (`firstline=2`, `numparams=2`, `is_vararg=0`, `nups=1`); returned bytes are
  byte-identical to the slot's `\x1bLua-dummy` output;
- slot returning non-zero raises a distinguishable `host callback error`;
- both `lua_ds_clear_puc_sources` and `jit.puc_dump_clear()` make a subsequent
  dump of an already-compiled function fail with `source unavailable`;
- two states keep independent slots: one registered, one unavailable, then
  independently registered.

The host side (compiling source into PUC 5.1 bytecode) is intentionally
**not** implemented here; that is #8b-2b.
