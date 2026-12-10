# LuaJIT surface scrub policy

`luajit_surface.lua` is an original implementation for DST-luaJIT-rs (version
`dstjit-luajit-surface-2`), not copied from an upstream Lua file.

## API

```lua
local surface = assert(loadfile("assets/luajit_surface.lua"))()
local env = surface.make_env(modinfo)
```

Authorization is determined **only** by `modinfo.luajit_compatible`:

- `true` — full LuaJIT surface: `jit`, `bit`, LuaJIT table/string/debug
  extensions, `loadlib`, and `require("ffi")`;
- table — per-field grants:

  | field | grants |
  | --- | --- |
  | `ffi` | `require("ffi")` |
  | `jit` | `jit`, `require("jit")`, `jit.opt`, `jit.util`, `jit.profile` |
  | `bit` | global `bit` |
  | `table` | `table.new`, `table.clear`, `table.clone` |
  | `string` | `string.buffer` |
  | `debug` | `debug.upvalueid`, `debug.upvaluejoin` |
  | `loadlib` | `package.loadlib` / global `loadlib` |
  | `extensions` | shorthand for the `table`, `string`, `debug` rows |

- anything else or absent — no LuaJIT surface. A string such as `"true"`, a
  `false` value, an empty table, a mod name containing `luajit`, and the
  caller's stack are all non-authorizing.

## Default (unauthorized) environment

- `jit`, `bit`, `ffi`, `loadlib` are hidden;
- `table.new`/`table.clear`/`table.clone`, `string.buffer` and
  `debug.upvalueid`/`debug.upvaluejoin` are removed when present;
- `package.preload` and `package.loaded` copies drop every LuaJIT module
  (`ffi`, `bit`, `jit*`, `table.new`, `table.clear`, `table.clone`,
  `string.buffer`);
- `require` gates those module names, so LuaJIT's global `package.loaded` /
  `package.preload` cache cannot be used as a bypass, and raises the stock
  message `module '<name>' not found`;
- `package.loaders` (and `searchers` when present) are wrapped with the same
  gate, so calling a loader directly cannot load `ffi` or an extension;
- non-LuaJIT modules still resolve through the stock `require`;
- PUC 5.1 `newproxy` remains available.

LuaJIT 2.1 has no extra entry in `package.loaders` (its four loaders are the
stock preload/Lua/C/root loaders); the FFI/extension shortcut lives in
`package.preload` and is scrubbed and gated above.

## Test

```sh
python3 tools/authz-test.py
```

46 checks pass: default hiding, stock `require` errors for every gated module,
full authorization, six per-field table grants, the name/call-stack negatives,
and global-package isolation across environments.
