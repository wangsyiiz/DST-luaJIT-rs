# Official reference implementation provenance

This directory now contains the **single** reference implementation:
official lua.org Lua 5.1.5 compiled with the compiler recorded in the target
binary.

| field | value |
|---|---|
| source URL | https://www.lua.org/ftp/lua-5.1.5.tar.gz |
| local tarball | `/tmp/lua-5.1.5.tar.gz` |
| download date | 2026-12-10 (provided locally; hashes verified 2026-12-10) |
| tarball size | 221213 bytes |
| MD5 | `2e115fe26e435e33b0d5c022e4490567` |
| SHA-256 | `2640fc56a795f29d28ef15e13c34a47e223960b0240e8cb0a82d9b0738695333` |
| extracted tree | `vendor/lua-5.1.5` (official tarball contents, no upstream repo copy) |
| version macros | `LUA_VERSION "Lua 5.1"`, `LUA_RELEASE "Lua 5.1.5"`, `LUA_VERSION_NUM 501` |

## Compiler

```
$ gcc-9 --version | head -1
gcc-9 (Ubuntu 9.4.0-1ubuntu1~20.04.2) 9.4.0
```

This matches the target's `.comment`:

```
GCC: (Ubuntu 9.4.0-1ubuntu1~20.04.2) 9.4.0
```

## Build

`tools/shortbody/build-ref-gcc9.sh`:

```
gcc-9 -O2 -g -fPIC -DLUA_USE_LINUX -I vendor/lua-5.1.5/src -c <core+lib>.c
gcc-9 -shared -nostartfiles -Wl,-soname,liblua51ref-gcc9.so -o artifacts/liblua51ref-gcc9.so <objs> -lm -ldl
build/refexport artifacts/liblua51ref-gcc9.so artifacts/ref-functions-gcc9.json \
  --lua-version "Lua 5.1.5" --compiler "gcc 9.4.0 -O2 -g -fPIC -DLUA_USE_LINUX"
```

`-nostartfiles` only avoids needing Ubuntu's multiarch `crti.o` on this Fedora
host; function code and `.symtab` are unaffected. The library is not stripped.

Reproducibility: the build sets `SOURCE_DATE_EPOCH=0`; rebuilding produced
byte-identical outputs.

## Artifacts

| file | bytes | sha256 |
|---|---:|---|
| `liblua51ref-gcc9.so` | 944888 | `8c1f2c67d9f4a5e62d28e9c9d87c394832520d5e5e7f532e089f13e776b4be2b` |
| `ref-functions-gcc9.json` | 92605 | `e372343be3496c1b92ca3922e3c7b1105a5cdcb946048a1502dcacb327ebb694` |

Verified: ELF64 x86-64 shared object, `.symtab` present, `lua_gettop` /
`luaL_argerror` exported, `LUA_RELEASE` 5.1.5, 551 functions in the table.

## Short-body rerun

Against the target binary with `tools/shortbody`:

| reference | 104 coverage | C2 (31) | regressions (7) |
|---|---:|---:|---:|
| this official GCC 9.4 build | **80/104** | **24/31** | **6/7** |
| previous GCC 9.4 build of the Klei-patched tree | 82/104 | 25/31 | 6/7 |
| previous GCC 16 build (deprecated) | 19/104 | 10/31 | 0/7 |

The GCC 9.4 rerun is **not** 82/25/6 because the previous build used the
Klei-patched source tree, while this build uses official lua.org 5.1.5. The
only differences are the two Klei-only APIs: `luaL_checkboolean` (tier B) and
`luaL_optboolean` (tier C2) do not exist in stock 5.1.5. Comparing all 104
results, the other 102 names have identical status/RVA; the delta is exactly
-2 total and -1 C2. The 6/7 regression result is unchanged (`lua_settop`
remains a 0-hit miss; target 88 B vs 72 B stock GCC 9.4 body).

## Deprecated

The previous reference artifacts are moved to `deprecated/` with a
`DEPRECATED.md`; they are not referenced by `tools/shortbody`.
