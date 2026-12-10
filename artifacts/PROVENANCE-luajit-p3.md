# P3 patch: reject precompiled LuaJIT bytecode

Base source is the official LuaJIT v2.1 tarball documented in
`PROVENANCE-luajit.md`:

```
sha256 9d01c03b8af338080f7200239e7fa4d42a69a92c16c78e8d10b3fdbe856a622e
```

## Patch

| field | value |
|---|---|
| patch | `patches/p3-reject-lj-bytecode.patch` |
| patch sha256 | `d50ac35b32de734116ac9b173f1eec82893b34a41d0b540e64a3df756d87f799` |
| base tree | pristine `vendor/luajit-2.1` (build script re-extracts it from the tarball) |

The patch is applied by `tools/build-luajit.sh --with-patches p3` to a build
copy (`build/luajit-p3-src`), so `vendor/luajit-2.1` stays pristine.

Changes:

- `src/lj_obj.h`: append `uint8_t ds_allow_lj_bytecode` to `global_State`
  (per-VM state; full rebuild regenerates DynASM-dependent artifacts).
- `src/lj_state.c`: initialize it to 0 in `lj_state_newstate`.
- `src/lj_api.c`: export `lua_ds_allow_lj_bytecode(lua_State *, int)`.
- `src/lua.h`: declare the new API.
- `src/lj_bcread.c`: in `lj_bcread`, if the chunk starts with `\x1bLJ`
  (`BCDUMP_HEAD1/2/3`) and the state did not opt in, throw
  `binary chunk rejected: precompiled LuaJIT bytecode is not allowed`.
  `\x1bLua` (PUC 5.1) falls through to the original incompatible-bytecode
  error. Source chunks are untouched.

## Build

```
$ tools/build-luajit.sh --with-patches p3
make -C build/luajit-p3-src/src BUILDMODE=shared -j$(nproc) \
  CFLAGS="-O2 -g -fPIC" CCDEBUG=-g TARGET_STRIP=@:
```

Compiler: `gcc (GCC) 16.2.1 20261029 (Red Hat 16.2.1-3)`.
`CCDEBUG=-g TARGET_STRIP=@:` prevent the stock Makefile from stripping.
`SOURCE_DATE_EPOCH=0`; two clean p3 builds produced byte-identical output.

## Artifacts

| file | bytes | sha256 |
|---|---:|---|
| `artifacts/libluajit.so` (unpatched baseline) | 3304128 | `cae12e3e31a9eb071036aeb89f2bd4f99740d2c5f97e71b4d4bc3db0d6c05a76` |
| `artifacts/libluajit-p3.so` | 3305304 | `a296d11b122d899b1ce465f449401ab3a6f9b330ac12123c1efa141e4a244832` |

`libluajit-p3.so` keeps `.symtab` (not stripped), has 144 exported
`lua_/luaL_/luaopen_` symbols (the extra one is
`lua_ds_allow_lj_bytecode`), and `ldd` has no `liblua*` dependency.

## Behavior tests (`tools/p3-test.py`)

All pass:

- a) default state + LJ chunk: rejected, message contains
  `binary chunk rejected`;
- b) `lua_ds_allow_lj_bytecode(L,1)` + same chunk: loads and returns 42;
- c) `load("return 1")` source: unaffected;
- d) PUC 5.1 `\x1bLua` bytecode: rejected as incompatible, no crash and no P3
  message;
- e) two states: one opted in and one default, independent; opting the second
  in later works;
- f) Lua-level `load(binary)` and `loadstring(binary)`: rejected;
- g) `loadfile()` (the `require` backend): rejected;
- h) `require("p3mod")`: default rejected, `allow=1` loads and returns 42.
