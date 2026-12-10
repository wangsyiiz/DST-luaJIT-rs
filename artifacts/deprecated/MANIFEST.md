# Reference module artifacts

Built 2026-12-10 in `refbuild` (branch `jerry/refbuild`).

| file | bytes | sha256 |
|---|---:|---|
| `liblua51ref.so` | 844832 | `14d0c8638ca1c21246dda2aac4d1fb8ac9098c68ab1a1ef852cdeda18794013e` |
| `ref-functions.json` | 90308 | `940239720cff6a6f74d358713f407e40c391077a820fed2ded6a62922c8c493f` |

## Source

- Used the dispatch's source tree: `DontStarveLuaJIT2/src/lua51original/src`,
  vendored under `vendor/lua-5.1.5`.
- It is **Lua 5.1.5 with Klei/DST extensions**, not stock PUC: it adds
  `luaL_checkboolean`, `luaL_optboolean`, `lua_string_dump`,
  `lua_settimeslice`, the execution-error trio, and patches
  `lua_checkstack`/`luaD_precall`. `docs/clues_server.json` names this
  exact tree as its source, and its 104-API list contains the Klei-only
  `luaL_checkboolean`/`luaL_optboolean`, so this tree is the correct ground
  truth (a stock PUC build would miss them). Details and per-file hashes:
  `vendor/lua-5.1.5/SOURCE_PROVENANCE.txt`.
- `luaconf.h` comes from the tree's `luaconf.h.orig`; only difference from
  stock is a removed WASI guard around `LUA_USE_POPEN` (no Linux effect).

## Build

- `tools/build-ref.sh` -> `gcc -O2 -g -fPIC -DLUA_USE_LINUX -shared ... -lm -ldl`,
  not stripped (keeps `.symtab` and debug info).
- `tools/export-ref.sh` -> `tools/refexport.c` reads `.symtab` and
  `objdump -d`; `strings` are C strings at RIP-relative `.rodata` targets,
  `callees` are direct calls resolved to same-module function symbols.
- Rebuild is byte-identical over two builds; the JSON export is byte-identical
  over repeated runs.

## Verification (`tools/verify-ref.sh`)

- `file`: ELF 64-bit LSB shared object, x86-64, with debug_info, not stripped.
- `.symtab` present; `lua_gettop`, `luaL_argerror` and the Klei extension
  symbols are exported.
- 515 functions, 182 with non-empty `strings`; metadata version is 5.1.5.
  (514 unique names: the local static `writer` exists in lapi.c and ldump.c;
  both entries are kept and are address-distinct.)
- `lua_gettop`: start 0x13b0, end 0x13bd, size 13 (<= 32).
- `luaL_argerror` strings include `bad argument #%d (%s)` (also the
  `to '%s'` variant, `calling '%s' on bad self (%s)`, `method`, `n`, `?`);
  callees: `luaL_error`, `lua_getinfo`, `lua_getstack`.
- Every entry has name/start/end/size and `end == start + size`.
- 102/104 APIs from `docs/clues_server.json` are present by name. The two
  missing ones, `lua_getfuncchunkname` and `lua_setfuncchunkname`, do not
  exist anywhere in the source tree (tier "M", decompilation needed).
