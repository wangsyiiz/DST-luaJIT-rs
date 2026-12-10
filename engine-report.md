# engine-report
# target=/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64
# reference=/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json
# resolved=90 failed=19 L1=83 L2=3 L3=4
# analyst104 resolved=85/104 failed=19 L1=78 L2=3 L3=4
# function_table spans=12203 fde=12203 cfg_spans=249956 coverage=0.9785
# name | how | rva | votes | score | second | pattern_len | reason
luaG_typeerror | L1 | 0x4229d0 | 1.000 | 214.000 | 0.000 | 214 | -
luaH_next | L1 | 0x42a3a0 | 1.000 | 124.000 | 0.000 | 124 | -
luaL_addlstring | L1 | 0x42ef50 | 1.000 | 107.000 | 0.000 | 107 | -
luaL_addvalue | L1 | 0x42f110 | 1.000 | 210.000 | 0.000 | 210 | -
luaL_argerror | L1 | 0x42e470 | 1.000 | 252.000 | 0.000 | 252 | -
luaL_buffinit | L1 | 0x42f1f0 | 1.000 | 23.000 | 0.000 | 23 | -
luaL_callmeta | L1 | 0x42ebc0 | 1.000 | 109.000 | 0.000 | 109 | -
luaL_checkany | L1 | 0x42e780 | 1.000 | 65.000 | 0.000 | 65 | -
luaL_checkboolean | L4 | - | 0.000 | 0.000 | 0.000 | 0 | 参考实现中没有该函数（宏/内联/缺失）
luaL_checkinteger | L1 | 0x42ea00 | 1.000 | 91.000 | 0.000 | 91 | -
luaL_checklstring | L1 | 0x42e7d0 | 1.000 | 76.000 | 0.000 | 76 | -
luaL_checknumber | L1 | 0x42e930 | 1.000 | 118.000 | 0.000 | 118 | -
luaL_checkoption | L1 | 0x42e890 | 1.000 | 156.000 | 0.000 | 156 | -
luaL_checkstack | L1 | 0x42e6e0 | 1.000 | 65.000 | 0.000 | 65 | -
luaL_checktype | L1 | 0x42e730 | 1.000 | 70.000 | 0.000 | 70 | -
luaL_checkudata | L1 | 0x42e640 | 1.000 | 156.000 | 0.000 | 156 | -
luaL_error | L1 | 0x42e380 | 1.000 | 233.000 | 0.000 | 233 | -
luaL_findtable | L1 | 0x42ec30 | 1.000 | 126.000 | 0.000 | 126 | -
luaL_getmetafield | L1 | 0x42eb30 | 1.000 | 138.000 | 0.000 | 138 | -
luaL_gsub | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
luaL_loadbuffer | L1 | 0x42f660 | 1.000 | 74.000 | 0.000 | 74 | -
luaL_loadstring | L2 | 0x2c4d10 | 6.000 | 12.000 | 7.000 | 20 | -
luaL_newmetatable | L1 | 0x42e5c0 | 1.000 | 120.000 | 0.000 | 120 | -
luaL_openlib | L1 | 0x42ed70 | 1.000 | 127.000 | 0.000 | 127 | -
luaL_openlibs | L2 | 0x42f720 | 3.000 | 9.000 | 3.800 | 20 | -
luaL_optboolean | L4 | - | 0.000 | 0.000 | 0.000 | 0 | 参考实现中没有该函数（宏/内联/缺失）
luaL_optinteger | L1 | 0x42eaf0 | 1.000 | 56.000 | 0.000 | 56 | -
luaL_optlstring | L1 | 0x42e820 | 1.000 | 105.000 | 0.000 | 105 | -
luaL_optnumber | L1 | 0x42e9b0 | 1.000 | 66.000 | 0.000 | 66 | -
luaL_prepbuffer | L1 | 0x42ef10 | 1.000 | 51.000 | 0.000 | 51 | -
luaL_pushresult | L1 | 0x42efc0 | 1.000 | 34.000 | 0.000 | 34 | -
luaL_ref | L1 | 0x42f210 | 1.000 | 229.000 | 0.000 | 229 | -
luaL_unref | L1 | 0x42f300 | 1.000 | 107.000 | 0.000 | 107 | -
luaL_where | L1 | 0x42e2e0 | 1.000 | 157.000 | 0.000 | 157 | -
lua_atpanic | L1 | 0x4200d0 | 1.000 | 26.000 | 0.000 | 26 | -
lua_call | L1 | 0x4211a0 | 1.000 | 81.000 | 0.000 | 81 | -
lua_checkstack | L1 | 0x41ffc0 | 1.000 | 157.000 | 0.000 | 157 | -
lua_close | L1 | 0x429cb0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_concat | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_createtable | L3 | 0x420d20 | 0.000 | 6.000 | 0.000 | 0 | -
lua_dump | L1 | 0x421320 | 1.000 | 55.000 | 0.000 | 55 | -
lua_equal | L1 | 0x4204a0 | 1.000 | 95.000 | 0.000 | 95 | -
lua_error | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 切段后无 5..16 条指令且非通配≥5 的窗口; L3: 无 A/回归锚
lua_gc | L1 | 0x421370 | 1.000 | 16.000 | 0.000 | 16 | -
lua_getfenv | L1 | 0x420df0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_getfield | L1 | 0x420c20 | 1.000 | 129.000 | 0.000 | 129 | -
lua_getfuncchunkname | L4 | - | 0.000 | 0.000 | 0.000 | 0 | 参考实现中没有该函数（宏/内联/缺失）
lua_getinfo | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_getmetatable | L1 | 0x420d90 | 1.000 | 32.000 | 0.000 | 32 | -
lua_getstack | L1 | 0x4221d0 | 1.000 | 131.000 | 0.000 | 131 | -
lua_gettable | L1 | 0x420bf0 | 1.000 | 42.000 | 0.000 | 42 | -
lua_gettop | L1 | 0x420140 | 1.000 | 17.000 | 0.000 | 17 | -
lua_getupvalue | L1 | 0x421650 | 1.000 | 32.000 | 0.000 | 32 | -
lua_insert | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_iscfunction | L1 | 0x420390 | 1.000 | 36.000 | 0.000 | 36 | -
lua_isnumber | L1 | 0x4203c0 | 1.000 | 86.000 | 0.000 | 86 | -
lua_isstring | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_lessthan | L1 | 0x420500 | 1.000 | 79.000 | 0.000 | 79 | -
lua_load | L1 | 0x4212b0 | 1.000 | 111.000 | 0.000 | 111 | -
lua_newindex | L1 | 0x420e60 | 1.000 | 43.000 | 0.000 | 43 | -
lua_newstate | L1 | 0x429a50 | 1.000 | 32.000 | 0.000 | 32 | -
lua_newthread | L3 | 0x4200f0 | 0.000 | 5.429 | 0.000 | 0 | -
lua_newuserdata | L2 | 0x4215c0 | 3.000 | 8.636 | 0.000 | 38 | -
lua_next | L1 | 0x4214e0 | 1.000 | 54.000 | 0.000 | 54 | -
lua_objlen | L1 | 0x4206f0 | 1.000 | 108.000 | 0.000 | 108 | -
lua_pcall | L1 | 0x421200 | 1.000 | 176.000 | 0.000 | 176 | -
lua_pushboolean | L1 | 0x420b80 | 1.000 | 16.000 | 0.000 | 16 | -
lua_pushcclosure | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushfstring | L1 | 0x4209c0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_pushinteger | L1 | 0x420880 | 1.000 | 24.000 | 0.000 | 24 | -
lua_pushlightuserdata | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushlstring | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushnil | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushnumber | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushstring | L1 | 0x420920 | 1.000 | 32.000 | 0.000 | 32 | -
lua_pushthread | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_pushvalue | L3 | 0x420320 | 0.000 | 5.000 | 0.000 | 0 | -
lua_pushvfstring | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_rawequal | L1 | 0x420450 | 1.000 | 79.000 | 0.000 | 79 | -
lua_rawget | L1 | 0x420cb0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_rawgeti | L1 | 0x420ce0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_rawset | L1 | 0x420f20 | 1.000 | 32.000 | 0.000 | 32 | -
lua_rawseti | L1 | 0x420fa0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_remove | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_replace | L1 | 0x420250 | 1.000 | 32.000 | 0.000 | 32 | -
lua_resume | L1 | 0x4239f0 | 1.000 | 208.000 | 0.000 | 208 | -
lua_setfenv | L1 | 0x421100 | 1.000 | 32.000 | 0.000 | 32 | -
lua_setfield | L1 | 0x420e90 | 1.000 | 133.000 | 0.000 | 133 | -
lua_setfuncchunkname | L4 | - | 0.000 | 0.000 | 0.000 | 0 | 参考实现中没有该函数（宏/内联/缺失）
lua_setmetatable | L1 | 0x421020 | 1.000 | 24.000 | 0.000 | 24 | -
lua_settable | L1 | 0x420e60 | 1.000 | 43.000 | 0.000 | 43 | -
lua_settop | L3 | 0x420160 | 0.000 | 5.333 | 0.000 | 0 | -
lua_setupvalue | L1 | 0x4216c0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_status | L1 | 0x421360 | 1.000 | 9.000 | 0.000 | 9 | -
lua_toboolean | L1 | 0x420610 | 1.000 | 55.000 | 0.000 | 55 | -
lua_tocfunction | L1 | 0x420760 | 1.000 | 35.000 | 0.000 | 35 | -
lua_tointeger | L1 | 0x4205b0 | 1.000 | 87.000 | 0.000 | 87 | -
lua_tolstring | L1 | 0x420650 | 1.000 | 24.000 | 0.000 | 24 | -
lua_tonumber | L1 | 0x420550 | 1.000 | 85.000 | 0.000 | 85 | -
lua_topointer | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_tostring | L1 | 0x420650 | 1.000 | 24.000 | 0.000 | 24 | -
lua_tothread | L1 | 0x4207c0 | 1.000 | 25.000 | 0.000 | 25 | -
lua_touserdata | L1 | 0x420790 | 1.000 | 47.000 | 0.000 | 47 | -
lua_type | L1 | 0x420350 | 1.000 | 31.000 | 0.000 | 31 | -
lua_typename | L1 | 0x420370 | 1.000 | 31.000 | 0.000 | 31 | -
lua_xmove | L1 | 0x420060 | 1.000 | 32.000 | 0.000 | 32 | -
lua_yield | L1 | 0x423ac0 | 1.000 | 80.000 | 0.000 | 80 | -
luaopen_base | L1 | 0x435a50 | 1.000 | 125.000 | 0.000 | 125 | -
luaopen_io | L1 | 0x430c60 | 1.000 | 32.000 | 0.000 | 32 | -
