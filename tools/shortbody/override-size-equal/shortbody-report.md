# scan_by_short_body prototype report

- reference: `/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so` (Lua 5.1.5)
- reference .text: 0x1b50..0x1cb29
- target: `/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64`
- target .text: 0x40da0..0x43c345, 12203 FDEs
- clue list: `/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/docs/clues_server.json`
- reference compiler: `GCC: (Ubuntu 9.4.0-1ubuntu1~20.04.2) 9.4.0`
- target compiler: `GCC: (Ubuntu 9.4.0-1ubuntu1~20.04.2) 9.4.0`

## Summary

- 104-clue coverage: **85/104** resolved
- C2 (pure accessors): **27/31** resolved
- tier A: 5/6
- tier B: 30/38
- tier C1: 22/25
- tier C2: 27/31
- tier M: 1/4
- regressions: 6/7 same RVA

## Regressions

| name | resolved | expected rva | actual rva | pattern_kind | reason | pass |
|---|---|---|---|---|---|---|
| luaG_typeerror | y | 0x4229d0 | 0x4229d0 | sig214 | - | PASS |
| luaH_next | y | 0x42a3a0 | 0x42a3a0 | sig128 | - | PASS |
| luaL_argerror | y | 0x42e470 | 0x42e470 | sig252 | - | PASS |
| lua_newstate | y | 0x429a50 | 0x429a50 | sig32 | - | PASS |
| lua_pcall | y | 0x421200 | 0x421200 | sig176 | - | PASS |
| lua_settop | n | 0x420160 | - | prefix | 0 命中 | FAIL |
| luaopen_base | y | 0x435a50 | 0x435a50 | sig128 | - | PASS |

## Required probes

| name | resolved | rva | reason |
|---|---|---|---|
| lua_gettop | y | 0x420140 | - |
| lua_close | y | 0x429cb0 | - |
| lua_gc | y | 0x421370 | - |
| lua_pushnil | y | 0x420840 | - |

## All clue APIs

| name | tier | resolved | rva | pattern_kind | hits | entries | tie_diff | size_ref | size_target | reason |
|---|---|---|---|---|---|---|---|---|---|---|
| luaL_addlstring | C2 | y | 0x42ef50 | sig107 | 1 | 1 | 0 | 107 | 107 | - |
| luaL_addvalue | B | y | 0x42f110 | sig210 | 1 | 1 | 0 | 210 | 210 | - |
| luaL_argerror | A | y | 0x42e470 | sig252 | 1 | 1 | 0 | 252 | 252 | - |
| luaL_buffinit | C2 | y | 0x42f1f0 | whole | 1 | 1 | 0 | 23 | 23 | - |
| luaL_callmeta | B | y | 0x42ebc0 | sig109 | 1 | 1 | 0 | 109 | 109 | - |
| luaL_checkany | A | y | 0x42e780 | sig65 | 1 | 1 | 0 | 65 | 65 | - |
| luaL_checkboolean | B | n | - | - | - | - | - | 0 | - | 参考实现无此函数 |
| luaL_checkinteger | B | y | 0x42ea00 | sig91 | 1 | 1 | 0 | 91 | 91 | - |
| luaL_checklstring | B | y | 0x42e7d0 | sig76 | 1 | 1 | 0 | 76 | 76 | - |
| luaL_checknumber | B | y | 0x42e930 | sig118 | 1 | 1 | 0 | 118 | 118 | - |
| luaL_checkoption | B | y | 0x42e890 | sig156 | 1 | 1 | 0 | 156 | 156 | - |
| luaL_checkstack | A | y | 0x42e6e0 | sig65 | 1 | 1 | 0 | 65 | 65 | - |
| luaL_checktype | B | y | 0x42e730 | sig70 | 1 | 1 | 0 | 70 | 70 | - |
| luaL_checkudata | B | y | 0x42e640 | sig156 | 1 | 1 | 0 | 156 | 156 | - |
| luaL_error | B | y | 0x42e380 | sig233 | 1 | 1 | 0 | 233 | 233 | - |
| luaL_findtable | B | y | 0x42ec30 | sig128 | 1 | 1 | 0 | 305 | 305 | - |
| luaL_getmetafield | C2 | y | 0x42eb30 | sig138 | 1 | 1 | 0 | 138 | 138 | - |
| luaL_gsub | B | n | - | sig241 | - | - | - | 241 | - | 0 命中 |
| luaL_loadbuffer | C2 | y | 0x42f660 | sig74 | 1 | 1 | 0 | 74 | 74 | - |
| luaL_loadstring | M | n | - | sig32 | - | - | - | 49 | - | 0 命中 |
| luaL_newmetatable | B | y | 0x42e5c0 | sig120 | 1 | 1 | 0 | 120 | 120 | - |
| luaL_openlib | M | y | 0x42ed70 | sig128 | 1 | 1 | 0 | 391 | 391 | - |
| luaL_openlibs | B | y | 0x42f720 | sig24 | 1 | 1 | 0 | 89 | 182 | - |
| luaL_optboolean | C2 | n | - | - | - | - | - | 0 | - | 参考实现无此函数 |
| luaL_optinteger | C2 | y | 0x42eaf0 | sig56 | 1 | 1 | 0 | 56 | 56 | - |
| luaL_optlstring | B | y | 0x42e820 | sig105 | 1 | 1 | 0 | 105 | 105 | - |
| luaL_optnumber | C2 | y | 0x42e9b0 | sig66 | 1 | 1 | 0 | 66 | 66 | - |
| luaL_prepbuffer | B | y | 0x42ef10 | sig51 | 1 | 1 | 0 | 51 | 51 | - |
| luaL_pushresult | B | y | 0x42efc0 | sig34 | 1 | 1 | 0 | 34 | 34 | - |
| luaL_ref | C2 | y | 0x42f210 | sig229 | 1 | 1 | 0 | 229 | 229 | - |
| luaL_unref | C2 | y | 0x42f300 | sig107 | 1 | 1 | 0 | 107 | 107 | - |
| luaL_where | B | y | 0x42e2e0 | sig157 | 1 | 1 | 0 | 157 | 157 | - |
| lua_atpanic | C2 | y | 0x4200d0 | whole | 1 | 1 | 0 | 26 | 26 | - |
| lua_call | B | y | 0x4211a0 | sig81 | 1 | 1 | 0 | 81 | 81 | - |
| lua_checkstack | C2 | y | 0x41ffc0 | sig157 | 1 | 1 | 0 | 157 | 157 | - |
| lua_close | C2 | y | 0x429cb0 | sig32 | 1 | 1 | 0 | 121 | 137 | - |
| lua_concat | B | y | 0x421520 | sig24 | 1 | 1 | 0 | 143 | 149 | - |
| lua_createtable | B | n | - | sig95 | - | - | - | 95 | - | 0 命中 |
| lua_dump | C2 | y | 0x421320 | sig55 | 1 | 1 | 0 | 55 | 55 | - |
| lua_equal | C1 | y | 0x4204a0 | sig95 | 1 | 1 | 0 | 95 | 95 | - |
| lua_error | B | n | - | sig16 | 8 | 8 | 0 | 20 | - | 多 entry 且 ties>1 |
| lua_gc | C2 | y | 0x421370 | sig16 | 1 | 1 | 0 | 306 | 330 | - |
| lua_getfenv | C1 | y | 0x420df0 | sig32 | 1 | 1 | 0 | 109 | 109 | - |
| lua_getfield | B | y | 0x420c20 | sig129 | 1 | 1 | 0 | 129 | 129 | - |
| lua_getfuncchunkname | M | n | - | - | - | - | - | 0 | - | 参考实现无此函数 |
| lua_getinfo | B | n | - | sig16 | 4 | 4 | 0 | 1086 | - | 多 entry 且 ties>1 |
| lua_getmetatable | C1 | y | 0x420d90 | sig32 | 1 | 1 | 0 | 89 | 89 | - |
| lua_getstack | C2 | y | 0x4221d0 | whole | 1 | 1 | 0 | 131 | 131 | - |
| lua_gettable | B | y | 0x420bf0 | sig42 | 1 | 1 | 0 | 42 | 42 | - |
| lua_gettop | C2 | y | 0x420140 | whole | 1 | 1 | 0 | 17 | 17 | - |
| lua_getupvalue | C1 | y | 0x421650 | sig32 | 1 | 1 | 0 | 112 | 108 | - |
| lua_insert | C1 | n | - | sig16 | - | - | - | 68 | - | 0 命中 |
| lua_iscfunction | C1 | y | 0x420390 | sig36 | 1 | 1 | 0 | 36 | 36 | - |
| lua_isnumber | C1 | y | 0x4203c0 | sig86 | 1 | 1 | 0 | 86 | 86 | - |
| lua_isstring | C2 | n | - | sig16 | - | - | - | 30 | - | 0 命中 |
| lua_lessthan | B | y | 0x420500 | sig79 | 1 | 1 | 0 | 79 | 79 | - |
| lua_load | B | y | 0x4212b0 | sig111 | 1 | 1 | 0 | 111 | 111 | - |
| lua_newstate | C2 | y | 0x429a50 | sig32 | 1 | 1 | 0 | 563 | 595 | - |
| lua_newthread | C2 | n | - | sig12 | - | - | - | 71 | - | 0 命中 |
| lua_newuserdata | B | n | - | sig16 | - | - | - | 127 | - | 0 命中 |
| lua_next | B | y | 0x4214e0 | sig54 | 1 | 1 | 0 | 54 | 54 | - |
| lua_objlen | C1 | y | 0x4206f0 | sig108 | 1 | 1 | 0 | 108 | 108 | - |
| lua_pcall | B | y | 0x421200 | sig176 | 1 | 1 | 0 | 176 | 176 | - |
| lua_pushboolean | C2 | y | 0x420b80 | sig16 | 1 | 1 | 0 | 33 | 30 | - |
| lua_pushcclosure | C2 | y | 0x420ab0 | sig16 | 1 | 1 | 0 | 207 | 205 | - |
| lua_pushfstring | B | y | 0x4209c0 | sig32 | 1 | 1 | 0 | 230 | 238 | - |
| lua_pushinteger | C2 | y | 0x420880 | sig24 | 1 | 1 | 0 | 38 | 34 | - |
| lua_pushlightuserdata | C2 | y | 0x420ba0 | sig12 | 1 | 1 | 0 | 27 | 24 | - |
| lua_pushlstring | B | n | - | sig97 | - | - | - | 97 | - | 0 命中 |
| lua_pushnil | C2 | y | 0x420840 | sig16 | 1 | 1 | 0 | 24 | 21 | - |
| lua_pushnumber | C2 | y | 0x420860 | sig16 | 1 | 1 | 0 | 29 | 25 | - |
| lua_pushstring | C2 | y | 0x420920 | sig32 | 1 | 1 | 0 | 68 | 80 | - |
| lua_pushthread | C2 | y | 0x420bc0 | sig12 | 1 | 1 | 0 | 44 | 41 | - |
| lua_pushvalue | C1 | y | 0x420210 | sig16 | 2 | 2 | 27 | 37 | 64 | - |
| lua_pushvfstring | B | n | - | sig12 | - | - | - | 80 | - | 0 命中 |
| lua_rawequal | C1 | y | 0x420450 | sig79 | 1 | 1 | 0 | 79 | 79 | - |
| lua_rawget | C1 | y | 0x420cb0 | sig32 | 1 | 1 | 0 | 48 | 48 | - |
| lua_rawgeti | C1 | y | 0x420ce0 | sig32 | 1 | 1 | 0 | 54 | 50 | - |
| lua_rawset | B | y | 0x420f20 | sig32 | 1 | 1 | 0 | 106 | 118 | - |
| lua_rawseti | B | y | 0x420fa0 | sig32 | 1 | 1 | 0 | 106 | 118 | - |
| lua_remove | C1 | n | - | sig16 | - | - | - | 63 | - | 0 命中 |
| lua_replace | A | n | - | sig16 | 1 | 1 | 0 | 192 | 208 | 比例越界 |
| lua_resume | A | y | 0x4239f0 | sig208 | 1 | 1 | 0 | 208 | 208 | - |
| lua_setfenv | C1 | y | 0x421100 | sig32 | 1 | 1 | 0 | 155 | 155 | - |
| lua_setfield | B | y | 0x420e90 | sig133 | 1 | 1 | 0 | 133 | 133 | - |
| lua_setfuncchunkname | M | n | - | - | - | - | - | 0 | - | 参考实现无此函数 |
| lua_setmetatable | C1 | y | 0x421020 | sig24 | 1 | 1 | 0 | 264 | 214 | - |
| lua_settable | B | y | 0x420e60 | sig43 | 1 | 1 | 0 | 43 | 43 | - |
| lua_settop | C2 | n | - | prefix | - | - | - | 72 | - | 0 命中 |
| lua_setupvalue | C1 | y | 0x4216c0 | sig32 | 1 | 1 | 0 | 172 | 171 | - |
| lua_status | C2 | y | 0x421360 | whole | 1 | 1 | 0 | 9 | 9 | - |
| lua_toboolean | C1 | y | 0x420610 | whole | 1 | 1 | 0 | 55 | 55 | - |
| lua_tocfunction | C1 | y | 0x420760 | sig35 | 1 | 1 | 0 | 35 | 35 | - |
| lua_tointeger | C1 | y | 0x4205b0 | sig87 | 1 | 1 | 0 | 87 | 87 | - |
| lua_tolstring | C1 | y | 0x420650 | sig24 | 1 | 1 | 0 | 136 | 152 | - |
| lua_tonumber | C1 | y | 0x420550 | sig85 | 1 | 1 | 0 | 85 | 85 | - |
| lua_topointer | C1 | n | - | sig16 | - | - | - | 107 | - | 0 命中 |
| lua_tothread | C1 | y | 0x4207c0 | sig25 | 1 | 1 | 0 | 25 | 25 | - |
| lua_touserdata | C1 | y | 0x420790 | sig47 | 1 | 1 | 0 | 47 | 47 | - |
| lua_type | C1 | y | 0x420350 | sig31 | 1 | 1 | 0 | 31 | 31 | - |
| lua_typename | C2 | y | 0x420370 | sig31 | 1 | 1 | 0 | 31 | 31 | - |
| lua_xmove | C2 | y | 0x420060 | sig32 | 1 | 1 | 0 | 97 | 89 | - |
| lua_yield | A | y | 0x423ac0 | sig80 | 1 | 1 | 0 | 80 | 80 | - |
| luaopen_io | B | y | 0x430c60 | sig32 | 1 | 1 | 0 | 303 | 343 | - |
