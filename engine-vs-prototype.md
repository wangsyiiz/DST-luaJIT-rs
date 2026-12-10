# 原型 vs 引擎（官方 lua.org 5.1.5 GCC9 参考）

- 原型：80/104（任务描述 82 来自旧补丁树）
- 引擎（自底向上）：102/104
- 状态计数：{'both-same': 79, 'only-engine': 22, 'both-fail': 2, 'both-diff': 1}

| name | tier | 状态 | 原型 rva | 引擎 rva | 引擎 how | 引擎失败原因 |
|---|---|---|---:|---:|---|---|
| luaL_addlstring | C2 | both-same | 0x42ef50 | 0x42ef50 | L1 | - |
| luaL_addvalue | B | both-same | 0x42f110 | 0x42f110 | L1 | - |
| luaL_argerror | A | both-same | 0x42e470 | 0x42e470 | L1 | - |
| luaL_buffinit | C2 | both-same | 0x42f1f0 | 0x42f1f0 | L1 | - |
| luaL_callmeta | B | both-same | 0x42ebc0 | 0x42ebc0 | L1 | - |
| luaL_checkany | A | both-same | 0x42e780 | 0x42e780 | L1 | - |
| luaL_checkboolean | B | only-engine | - | 0x435590 | L1 | - |
| luaL_checkinteger | B | both-same | 0x42ea00 | 0x42ea00 | L1 | - |
| luaL_checklstring | B | both-same | 0x42e7d0 | 0x42e7d0 | L1 | - |
| luaL_checknumber | B | only-engine | - | 0x42e930 | L1 | - |
| luaL_checkoption | B | both-same | 0x42e890 | 0x42e890 | L1 | - |
| luaL_checkstack | A | both-same | 0x42e6e0 | 0x42e6e0 | L1 | - |
| luaL_checktype | B | both-same | 0x42e730 | 0x42e730 | L1 | - |
| luaL_checkudata | B | both-same | 0x42e640 | 0x42e640 | L1 | - |
| luaL_error | B | both-same | 0x42e380 | 0x42e380 | L1 | - |
| luaL_findtable | B | both-same | 0x42ec30 | 0x42ec30 | L1 | - |
| luaL_getmetafield | C2 | only-engine | - | 0x42eb30 | L1 | - |
| luaL_gsub | B | only-engine | - | 0x4384c0 | L1 | - |
| luaL_loadbuffer | C2 | both-same | 0x42f660 | 0x42f660 | L1 | - |
| luaL_loadstring | M | only-engine | - | 0x2c4d10 | L2 | - |
| luaL_newmetatable | B | both-same | 0x42e5c0 | 0x42e5c0 | L1 | - |
| luaL_openlib | M | both-same | 0x42ed70 | 0x42ed70 | L1 | - |
| luaL_openlibs | B | both-same | 0x42f720 | 0x42f720 | L1 | - |
| luaL_optboolean | C2 | both-fail | - | - | L4 | 参考实现中没有该函数（宏/内联/缺失） |
| luaL_optinteger | C2 | both-same | 0x42eaf0 | 0x42eaf0 | L1 | - |
| luaL_optlstring | B | both-same | 0x42e820 | 0x42e820 | L1 | - |
| luaL_optnumber | C2 | both-same | 0x42e9b0 | 0x42e9b0 | L1 | - |
| luaL_prepbuffer | B | both-same | 0x42ef10 | 0x42ef10 | L1 | - |
| luaL_pushresult | B | both-same | 0x42efc0 | 0x42efc0 | L1 | - |
| luaL_ref | C2 | both-same | 0x42f210 | 0x42f210 | L1 | - |
| luaL_unref | C2 | both-same | 0x42f300 | 0x42f300 | L1 | - |
| luaL_where | B | both-same | 0x42e2e0 | 0x42e2e0 | L1 | - |
| lua_atpanic | C2 | both-same | 0x4200d0 | 0x4200d0 | L1 | - |
| lua_call | B | both-same | 0x4211a0 | 0x4211a0 | L1 | - |
| lua_checkstack | C2 | only-engine | - | 0x41ffc0 | L1 | - |
| lua_close | C2 | both-same | 0x429cb0 | 0x429cb0 | L1 | - |
| lua_concat | B | both-same | 0x421520 | 0x421520 | L1 | - |
| lua_createtable | B | only-engine | - | 0x420d20 | L3 | - |
| lua_dump | C2 | only-engine | - | 0x421320 | L1 | - |
| lua_equal | C1 | both-same | 0x4204a0 | 0x4204a0 | L1 | - |
| lua_error | B | only-engine | - | 0x4214c0 | L1 | - |
| lua_gc | C2 | both-same | 0x421370 | 0x421370 | L1 | - |
| lua_getfenv | C1 | both-same | 0x420df0 | 0x420df0 | L1 | - |
| lua_getfield | B | both-same | 0x420c20 | 0x420c20 | L1 | - |
| lua_getfuncchunkname | M | only-engine | - | 0x4217d0 | L0 | - |
| lua_getinfo | B | both-fail | - | - | L4 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_getmetatable | C1 | both-same | 0x420d90 | 0x420d90 | L1 | - |
| lua_getstack | C2 | both-same | 0x4221d0 | 0x4221d0 | L1 | - |
| lua_gettable | B | both-same | 0x420bf0 | 0x420bf0 | L1 | - |
| lua_gettop | C2 | both-same | 0x420140 | 0x420140 | L1 | - |
| lua_getupvalue | C1 | both-same | 0x421650 | 0x421650 | L1 | - |
| lua_insert | C1 | only-engine | - | 0x420210 | L0 | - |
| lua_iscfunction | C1 | both-same | 0x420390 | 0x420390 | L1 | - |
| lua_isnumber | C1 | both-same | 0x4203c0 | 0x4203c0 | L1 | - |
| lua_isstring | C2 | only-engine | - | 0x420420 | L0 | - |
| lua_lessthan | B | both-same | 0x420500 | 0x420500 | L1 | - |
| lua_load | B | both-same | 0x4212b0 | 0x4212b0 | L1 | - |
| lua_newstate | C2 | both-same | 0x429a50 | 0x429a50 | L3 | - |
| lua_newthread | C2 | only-engine | - | 0x4200f0 | L3 | - |
| lua_newuserdata | B | only-engine | - | 0x4215c0 | L2 | - |
| lua_next | B | both-same | 0x4214e0 | 0x4214e0 | L1 | - |
| lua_objlen | C1 | both-same | 0x4206f0 | 0x4206f0 | L1 | - |
| lua_pcall | B | both-same | 0x421200 | 0x421200 | L1 | - |
| lua_pushboolean | C2 | both-same | 0x420b80 | 0x420b80 | L1 | - |
| lua_pushcclosure | C2 | both-same | 0x420ab0 | 0x420ab0 | L1 | - |
| lua_pushfstring | B | both-same | 0x4209c0 | 0x4209c0 | L1 | - |
| lua_pushinteger | C2 | both-same | 0x420880 | 0x420880 | L1 | - |
| lua_pushlightuserdata | C2 | both-same | 0x420ba0 | 0x420ba0 | L1 | - |
| lua_pushlstring | B | only-engine | - | 0x4208b0 | L0 | - |
| lua_pushnil | C2 | both-same | 0x420840 | 0x420840 | L1 | - |
| lua_pushnumber | C2 | both-same | 0x420860 | 0x420860 | L1 | - |
| lua_pushstring | C2 | both-same | 0x420920 | 0x420920 | L1 | - |
| lua_pushthread | C2 | both-same | 0x420bc0 | 0x420bc0 | L1 | - |
| lua_pushvalue | C1 | both-diff | 0x420210 | 0x420320 | L3 | - |
| lua_pushvfstring | B | only-engine | - | 0x420970 | L1 | - |
| lua_rawequal | C1 | both-same | 0x420450 | 0x420450 | L1 | - |
| lua_rawget | C1 | both-same | 0x420cb0 | 0x420cb0 | L1 | - |
| lua_rawgeti | C1 | both-same | 0x420ce0 | 0x420ce0 | L1 | - |
| lua_rawset | B | both-same | 0x420f20 | 0x420f20 | L1 | - |
| lua_rawseti | B | both-same | 0x420fa0 | 0x420fa0 | L1 | - |
| lua_remove | C1 | only-engine | - | 0x4201c0 | L0 | - |
| lua_replace | A | only-engine | - | 0x420250 | L1 | - |
| lua_resume | A | only-engine | - | 0x4239f0 | L1 | - |
| lua_setfenv | C1 | both-same | 0x421100 | 0x421100 | L1 | - |
| lua_setfield | B | both-same | 0x420e90 | 0x420e90 | L1 | - |
| lua_setfuncchunkname | M | only-engine | - | 0x421770 | L0 | - |
| lua_setmetatable | C1 | both-same | 0x421020 | 0x421020 | L1 | - |
| lua_settable | B | both-same | 0x420e60 | 0x420e60 | L1 | - |
| lua_settop | C2 | only-engine | - | 0x420160 | L3 | - |
| lua_setupvalue | C1 | both-same | 0x4216c0 | 0x4216c0 | L1 | - |
| lua_status | C2 | both-same | 0x421360 | 0x421360 | L1 | - |
| lua_toboolean | C1 | both-same | 0x420610 | 0x420610 | L1 | - |
| lua_tocfunction | C1 | both-same | 0x420760 | 0x420760 | L1 | - |
| lua_tointeger | C1 | both-same | 0x4205b0 | 0x4205b0 | L1 | - |
| lua_tolstring | C1 | both-same | 0x420650 | 0x420650 | L1 | - |
| lua_tonumber | C1 | both-same | 0x420550 | 0x420550 | L1 | - |
| lua_topointer | C1 | only-engine | - | 0x4207e0 | L0 | - |
| lua_tothread | C1 | both-same | 0x4207c0 | 0x4207c0 | L1 | - |
| lua_touserdata | C1 | both-same | 0x420790 | 0x420790 | L1 | - |
| lua_type | C1 | both-same | 0x420350 | 0x420350 | L1 | - |
| lua_typename | C2 | both-same | 0x420370 | 0x420370 | L1 | - |
| lua_xmove | C2 | both-same | 0x420060 | 0x420060 | L1 | - |
| lua_yield | A | both-same | 0x423ac0 | 0x423ac0 | L1 | - |
| luaopen_io | B | both-same | 0x430c60 | 0x430c60 | L1 | - |

## 差异清单

- only-proto: 
- only-engine: luaL_checkboolean, luaL_checknumber, luaL_getmetafield, luaL_gsub, luaL_loadstring, lua_checkstack, lua_createtable, lua_dump, lua_error, lua_getfuncchunkname, lua_insert, lua_isstring, lua_newthread, lua_newuserdata, lua_pushlstring, lua_pushvfstring, lua_remove, lua_replace, lua_resume, lua_setfuncchunkname, lua_settop, lua_topointer
- both-diff: lua_pushvalue
- both-fail: luaL_optboolean, lua_getinfo

## both-diff 说明

- lua_pushvalue：原型 sig16 假阳性 0x420210（lua_insert）；引擎 L3 给出 0x420320（正确）。
