# P1b host-side PUC dump bridge

`src/puc_dump.rs` implements the host side of `lua_ds_set_puc_dump`:

1. `PucDumpHost::install(L)` resolves `lua_ds_set_puc_dump` from the process
   and loads `artifacts/liblua51ref-gcc9.so` (override with
   `DSTJIT_PUC_LIB`).
2. It creates a private PUC state (`luaL_newstate` + `luaL_openlibs`) and
   registers a callback. The private state is never exposed to Lua/game code.
3. The callback compiles only `req.source` with `luaL_loadbuffer`, walks the
   PUC `Proto` tree, matches exactly one proto on
   `(firstline, numparams, is_vararg, nups)`, and calls PUC's own
   `luaU_dump` (resolved from the PUC `.symtab`, including local symbols).
   It never executes the chunk.
4. Zero or multiple matches, compile failure, or dump failure return non-zero;
   P1a turns that into `PUC 5.1 string.dump failed: host callback error`
   (distinct from `bridge unavailable`). The concrete reason is logged and is
   available through `PucDumpHost::take_last_error`.
5. `clear()` calls P1a's source clear, then replaces the slot with a static
   tombstone and closes the private PUC state. Old protos hit P1a's
   `source unavailable (cleared)` path; later chunks cannot call a dangling
   host pointer.

## Arch integration

This slice deliberately does not touch `dstjit-vm`'s `state_create`. After
`CreateLuaStateForCurrentVm` (`CreateStateForCurrentVm` in the arch branch)
creates a LuaJIT state, the arch side should:

```rust
let vm = unsafe { VmHandle::new(&loaded_luajit_library, state)? };
install_with_vm(&vm)?;   // keep `vm` alive with the state
```

The `VmHandle` resolves the two P1a symbols from the actual loaded library
handle (no second `dlopen` by path). Keep the handle alongside the state and
call `clear_puc_dump()` before `lua_close`.

`VmHandle::new_with_puc_path` is available when the PUC `.so` path is
configured; `DSTJIT_PUC_LIB` overrides the default for `VmHandle::new`.

## Tests

```
cargo test -p dstjit-host
```

6 tests pass:

- install, `string.dump(f)`, then `clear()`, then `string.dump(f)` on the
  same function: the first dump is PUC bytecode identical to direct PUC
  `lua_dump`, the second fails with the P1a cleared-source message and leaks
  no bytecode;
- byte-for-byte equality with direct PUC `lua_dump` for:
  - `return 1` — 95 bytes, sha256
    `ac59de1c3124f30c7522ed693dcd307f00d9452e6b9eb1877f6abedb327b3758`
  - nested-function chunk — 230 bytes, sha256
    `2ee0f6e8fb9b7d1f229fab737eda25a987586d7acf7628cb996982c67e462a82`
  - upvalue closure — 122 bytes, sha256
    `72c622eab2c29c0d916624f17e2ec8e4c84945cf6a6683c0fc3ef5070b6dbc06`
  - inner function nested inside an executed outer function — 104 bytes,
    sha256 `39f17ec0be7bab9d614474df6e716355e12ff7e961892f14f5d541779de8e748`
- ambiguous metadata (two same-line, zero-upvalue functions) returns an
  error; no `\x1bLJ` bytes leak;
- fabricated zero-match metadata and a syntax error both return failures;
- `clear()` makes an old proto fail with `source unavailable`, while the main
  LuaJIT `_G` marker remains untouched.

The host PUC library must retain `.symtab` because `luaU_dump` is a local
symbol in the PUC build; `artifacts/liblua51ref-gcc9.so` does.
