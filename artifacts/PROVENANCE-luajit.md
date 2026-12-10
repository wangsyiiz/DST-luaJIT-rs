# LuaJIT v2.1 reference build provenance

| field | value |
|---|---|
| source URL | https://github.com/LuaJIT/LuaJIT/archive/refs/heads/v2.1.tar.gz |
| official project | LuaJIT/LuaJIT (v2.1 branch) |
| local tarball | `/tmp/luajit-v2.1.tar.gz` |
| download date | 2026-12-10 |
| tarball size | 1,103,579 bytes |
| SHA-256 | `9d01c03b8af338080f7200239e7fa4d42a69a92c16c78e8d10b3fdbe856a622e` |
| extracted tree | `vendor/luajit-2.1/` |
| version | `LuaJIT 2.1.1795877850` (rolling build id from the v2.1 archive) |

No DST-specific patch and no `LUAJIT_ENABLE_LUA52COMPAT` were added; the build
is stock LuaJIT v2.1 with 5.1 semantics.

## Compiler

```
$ gcc --version | head -1
gcc (GCC) 16.2.1 20261029 (Red Hat 16.2.1-3)
```

`readelf -p .comment artifacts/libluajit.so`:

```
GCC: (GNU) 16.2.1 20261029 (Red Hat 16.2.1-3)
DynASM 1.5.0
```

## Build

`tools/build-luajit.sh` verifies the tarball and runs:

```
make -C vendor/luajit-2.1/src clean
make -C vendor/luajit-2.1/src BUILDMODE=shared -j$(nproc) \
  CFLAGS="-O2 -g -fPIC" CCDEBUG=-g TARGET_STRIP=@:
cp -a vendor/luajit-2.1/src/libluajit.so artifacts/libluajit.so
build/refexport artifacts/libluajit.so artifacts/luajit-functions.json \
  --lua-version "LuaJIT 2.1.1795877850" \
  --compiler "gcc 16.2.1 -O2 -g -fPIC"
```

`CCDEBUG=-g` / `TARGET_STRIP=@:` are required because LuaJIT's Makefile
otherwise runs `strip` on the shared library. The delivered `.so` is
**not stripped** and keeps `.symtab`.

Reproducibility: a clean rebuild with `SOURCE_DATE_EPOCH=0` produced
byte-identical `.so` and JSON files (no timestamps or random build IDs).

## Artifacts

| file | bytes | sha256 |
|---|---:|---|
| `artifacts/libluajit.so` | 3304128 | `cae12e3e31a9eb071036aeb89f2bd4f99740d2c5f97e71b4d4bc3db0d6c05a76` |
| `artifacts/luajit-functions.json` | 235062 | `54c49fa496074a44b184967d26c0f6f7d06b324d3fe97c06496a92db38f6a491` |

`libluajit.so` keeps its upstream SONAME `libluajit-5.1.so.2`; the file name in
`artifacts/` is normalized as requested.

## Verification

- `file`: ELF 64-bit LSB shared object, x86-64, with debug_info, not stripped.
- `readelf -S`: `.symtab` present.
- `nm -D artifacts/libluajit.so | grep -cE ' T (lua_|luaL_|luaopen_)'` = **143**.
- Present as `T`: `lua_newstate`, `luaL_newstate`, `lua_pcall`, `lua_settop`,
  `lua_gettop`, `lua_close`, `lua_gc`, `luaL_openlibs` (all 8 checked).
- `ldd`: `libm.so.6`, `libgcc_s.so.1`, `libc.so.6`, ld-linux; **no liblua***.
- `python3 tools/luajit-smoke.py`: `dlopen` succeeds; `luaL_newstate` returns a
  state; `luaL_openlibs` and `lua_close` execute; `lua_pcall` resolves.
- `luajit-functions.json`: 1557 functions (name/start/end/size/strings/callees),
  byte-identical across two exports.
