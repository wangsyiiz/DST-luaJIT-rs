# dstjit sign-report
# definition_revision=1 format_version=2
# build_id=17fdacd3f5f6601f+5facc560261f32f8
# anchor=lua_newstate rva=0x429a50 backup=lua_pcall rva=0x421200 distance=34896
# fde: count=12203 cie=32 hdr=Some(12203)
# text: 0x40da0..0x43c345
# engine: mode=size-equal reference_json=/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json reference_so=/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/liblua51ref-gcc9.so
# engine-report
# target=/home/jerry/source/dst-server/bin64/dontstarve_dedicated_server_nullrenderer_x64
# reference=/home/jerry/orca/workspaces/DST-luaJIT-rs/refbuild/artifacts/ref-functions-gcc9.json
# mode=size-equal
# resolved=107 failed=2 L1=93 L2=2 L3=5
# analyst104 resolved=102/104 failed=2 L1=88 L2=2 L3=5
# C2 resolved=30/31 (size_equal=true)
# bottom_up: luaL_checkboolean@0x435590(L1),luaL_gsub@0x4384c0(L1),lua_error@0x4214c0(L1),lua_getfuncchunkname@0x4217d0(L0),lua_insert@0x420210(L0),lua_isstring@0x420420(L0),lua_pushlstring@0x4208b0(L0),lua_pushvfstring@0x420970(L1),lua_remove@0x4201c0(L0),lua_setfuncchunkname@0x421770(L0),lua_topointer@0x4207e0(L0)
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
luaL_checkboolean | L1 | 0x435590 | 0.000 | 0.000 | 0.000 | 0 | -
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
luaL_gsub | L1 | 0x4384c0 | 0.000 | 0.000 | 0.000 | 0 | -
luaL_loadbuffer | L1 | 0x42f660 | 1.000 | 74.000 | 0.000 | 74 | -
luaL_loadstring | L2 | 0x2c4d10 | 6.000 | 12.000 | 7.000 | 20 | -
luaL_newmetatable | L1 | 0x42e5c0 | 1.000 | 120.000 | 0.000 | 120 | -
luaL_openlib | L1 | 0x42ed70 | 1.000 | 127.000 | 0.000 | 127 | -
luaL_openlibs | L1 | 0x42f720 | 1.000 | 20.000 | 0.000 | 20 | -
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
lua_concat | L1 | 0x421520 | 1.000 | 21.000 | 0.000 | 21 | -
lua_createtable | L3 | 0x420d20 | 0.000 | 6.000 | 0.000 | 0 | -
lua_dump | L1 | 0x421320 | 1.000 | 55.000 | 0.000 | 55 | -
lua_equal | L1 | 0x4204a0 | 1.000 | 95.000 | 0.000 | 95 | -
lua_error | L1 | 0x4214c0 | 0.000 | 0.000 | 0.000 | 0 | -
lua_gc | L1 | 0x421370 | 1.000 | 14.000 | 0.000 | 14 | -
lua_getfenv | L1 | 0x420df0 | 1.000 | 30.000 | 0.000 | 30 | -
lua_getfield | L1 | 0x420c20 | 1.000 | 129.000 | 0.000 | 129 | -
lua_getfuncchunkname | L0 | 0x4217d0 | 0.000 | 0.000 | 0.000 | 0 | -
lua_getinfo | L4 | - | 0.000 | 0.000 | 0.000 | 0 | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚
lua_getmetatable | L1 | 0x420d90 | 1.000 | 30.000 | 0.000 | 30 | -
lua_getstack | L1 | 0x4221d0 | 1.000 | 131.000 | 0.000 | 131 | -
lua_gettable | L1 | 0x420bf0 | 1.000 | 42.000 | 0.000 | 42 | -
lua_gettop | L1 | 0x420140 | 1.000 | 17.000 | 0.000 | 17 | -
lua_getupvalue | L1 | 0x421650 | 1.000 | 30.000 | 0.000 | 30 | -
lua_insert | L0 | 0x420210 | 0.000 | 0.000 | 0.000 | 0 | -
lua_iscfunction | L1 | 0x420390 | 1.000 | 36.000 | 0.000 | 36 | -
lua_isnumber | L1 | 0x4203c0 | 1.000 | 86.000 | 0.000 | 86 | -
lua_isstring | L0 | 0x420420 | 0.000 | 0.000 | 0.000 | 0 | -
lua_lessthan | L1 | 0x420500 | 1.000 | 79.000 | 0.000 | 79 | -
lua_load | L1 | 0x4212b0 | 1.000 | 111.000 | 0.000 | 111 | -
lua_newindex | L1 | 0x420e60 | 1.000 | 43.000 | 0.000 | 43 | -
lua_newstate | L3 | 0x429a50 | 0.000 | 4.667 | 0.000 | 0 | -
lua_newthread | L3 | 0x4200f0 | 0.000 | 5.429 | 0.000 | 0 | -
lua_newuserdata | L2 | 0x4215c0 | 3.000 | 8.636 | 0.000 | 38 | -
lua_next | L1 | 0x4214e0 | 1.000 | 54.000 | 0.000 | 54 | -
lua_objlen | L1 | 0x4206f0 | 1.000 | 108.000 | 0.000 | 108 | -
lua_pcall | L1 | 0x421200 | 1.000 | 176.000 | 0.000 | 176 | -
lua_pushboolean | L1 | 0x420b80 | 1.000 | 15.000 | 0.000 | 15 | -
lua_pushcclosure | L1 | 0x420ab0 | 1.000 | 13.000 | 0.000 | 13 | -
lua_pushfstring | L1 | 0x4209c0 | 1.000 | 31.000 | 0.000 | 31 | -
lua_pushinteger | L1 | 0x420880 | 1.000 | 24.000 | 0.000 | 24 | -
lua_pushlightuserdata | L1 | 0x420ba0 | 1.000 | 11.000 | 0.000 | 11 | -
lua_pushlstring | L0 | 0x4208b0 | 0.000 | 0.000 | 0.000 | 0 | -
lua_pushnil | L1 | 0x420840 | 1.000 | 15.000 | 0.000 | 15 | -
lua_pushnumber | L1 | 0x420860 | 1.000 | 15.000 | 0.000 | 15 | -
lua_pushstring | L1 | 0x420920 | 1.000 | 30.000 | 0.000 | 30 | -
lua_pushthread | L1 | 0x420bc0 | 1.000 | 11.000 | 0.000 | 11 | -
lua_pushvalue | L3 | 0x420320 | 0.000 | 5.000 | 0.000 | 0 | -
lua_pushvfstring | L1 | 0x420970 | 0.000 | 0.000 | 0.000 | 0 | -
lua_rawequal | L1 | 0x420450 | 1.000 | 79.000 | 0.000 | 79 | -
lua_rawget | L1 | 0x420cb0 | 1.000 | 29.000 | 0.000 | 29 | -
lua_rawgeti | L1 | 0x420ce0 | 1.000 | 31.000 | 0.000 | 31 | -
lua_rawset | L1 | 0x420f20 | 1.000 | 29.000 | 0.000 | 29 | -
lua_rawseti | L1 | 0x420fa0 | 1.000 | 32.000 | 0.000 | 32 | -
lua_remove | L0 | 0x4201c0 | 0.000 | 0.000 | 0.000 | 0 | -
lua_replace | L1 | 0x420250 | 1.000 | 32.000 | 0.000 | 32 | -
lua_resume | L1 | 0x4239f0 | 1.000 | 208.000 | 0.000 | 208 | -
lua_setfenv | L1 | 0x421100 | 1.000 | 32.000 | 0.000 | 32 | -
lua_setfield | L1 | 0x420e90 | 1.000 | 133.000 | 0.000 | 133 | -
lua_setfuncchunkname | L0 | 0x421770 | 0.000 | 0.000 | 0.000 | 0 | -
lua_setmetatable | L1 | 0x421020 | 1.000 | 24.000 | 0.000 | 24 | -
lua_settable | L1 | 0x420e60 | 1.000 | 43.000 | 0.000 | 43 | -
lua_settop | L3 | 0x420160 | 0.000 | 5.333 | 0.000 | 0 | -
lua_setupvalue | L1 | 0x4216c0 | 1.000 | 30.000 | 0.000 | 30 | -
lua_status | L1 | 0x421360 | 1.000 | 9.000 | 0.000 | 9 | -
lua_toboolean | L1 | 0x420610 | 1.000 | 55.000 | 0.000 | 55 | -
lua_tocfunction | L1 | 0x420760 | 1.000 | 35.000 | 0.000 | 35 | -
lua_tointeger | L1 | 0x4205b0 | 1.000 | 87.000 | 0.000 | 87 | -
lua_tolstring | L1 | 0x420650 | 1.000 | 22.000 | 0.000 | 22 | -
lua_tonumber | L1 | 0x420550 | 1.000 | 85.000 | 0.000 | 85 | -
lua_topointer | L0 | 0x4207e0 | 0.000 | 0.000 | 0.000 | 0 | -
lua_tostring | L1 | 0x420650 | 1.000 | 22.000 | 0.000 | 22 | -
lua_tothread | L1 | 0x4207c0 | 1.000 | 25.000 | 0.000 | 25 | -
lua_touserdata | L1 | 0x420790 | 1.000 | 47.000 | 0.000 | 47 | -
lua_type | L1 | 0x420350 | 1.000 | 31.000 | 0.000 | 31 | -
lua_typename | L1 | 0x420370 | 1.000 | 31.000 | 0.000 | 31 | -
lua_xmove | L1 | 0x420060 | 1.000 | 32.000 | 0.000 | 32 | -
lua_yield | L1 | 0x423ac0 | 1.000 | 80.000 | 0.000 | 80 | -
luaopen_base | L1 | 0x435a50 | 1.000 | 125.000 | 0.000 | 125 | -
luaopen_io | L1 | 0x430c60 | 1.000 | 28.000 | 0.000 | 28 | -

# name	how	rva	offset	fde_entry	hits	confidence	pattern_len	pattern_matches	method
luaG_typeerror	L1	0x4229d0	-28800	0x4229d0	1	high	23	1	landmark attempt to %s xref
luaH_next	L1	0x42a3a0	2384	0x42a3a0	1	high	23	1	landmark invalid key to 'next' xref
luaL_addlstring	L1	0x42ef50	21760	0x42ef50	1	high	14	1	
luaL_addvalue	L1	0x42f110	22208	0x42f110	1	high	14	1	
luaL_argerror	L1	0x42e470	18976	0x42e470	1	high	16	1	landmark bad argument #%d xref
luaL_buffinit	L1	0x42f1f0	22432	0x42f1f0	1	high	15	1	
luaL_callmeta	L1	0x42ebc0	20848	0x42ebc0	1	high	16	1	
luaL_checkany	L1	0x42e780	19760	0x42e780	1	high	32	1	
luaL_checkboolean	L1	0x435590	47936	0x435590	1	high	28	1	
luaL_checkinteger	L1	0x42ea00	20400	0x42ea00	1	high	46	1	
luaL_checklstring	L1	0x42e7d0	19840	0x42e7d0	1	high	48	1	
luaL_checknumber	L1	0x42e930	20192	0x42e930	1	high	22	1	
luaL_checkoption	L1	0x42e890	20032	0x42e890	1	high	16	1	
luaL_checkstack	L1	0x42e6e0	19600	0x42e6e0	1	high	24	1	
luaL_checktype	L1	0x42e730	19680	0x42e730	1	high	31	1	
luaL_checkudata	L1	0x42e640	19440	0x42e640	1	high	24	1	
luaL_error	L1	0x42e380	18736	0x42e380	1	high	20	1	
luaL_findtable	L1	0x42ec30	20960	0x42ec30	1	high	24	1	
luaL_getmetafield	L1	0x42eb30	20704	0x42eb30	1	high	24	1	
luaL_gsub	L1	0x4384c0	60016	0x4384c0	1	high	93	1	
luaL_loadbuffer	L1	0x42f660	23568	0x42f660	1	high	48	1	
luaL_loadstring	L2	0x2c4d10	-1461568	0x2c4d10	1	high	16	1	
luaL_newmetatable	L1	0x42e5c0	19312	0x42e5c0	1	high	12	1	
luaL_openlib	L1	0x42ed70	21280	0x42ed70	1	high	24	1	
luaL_openlibs	L1	0x42f720	23760	0x42f720	1	high	20	1	
luaL_optinteger	L1	0x42eaf0	20640	0x42eaf0	1	high	31	1	
luaL_optlstring	L1	0x42e820	19920	0x42e820	1	high	23	1	
luaL_optnumber	L1	0x42e9b0	20320	0x42e9b0	1	high	23	1	
luaL_prepbuffer	L1	0x42ef10	21696	0x42ef10	1	high	23	1	
luaL_pushresult	L1	0x42efc0	21872	0x42efc0	1	high	16	1	
luaL_ref	L1	0x42f210	22464	0x42f210	1	high	14	1	
luaL_unref	L1	0x42f300	22704	0x42f300	1	high	16	1	
luaL_where	L1	0x42e2e0	18576	0x42e2e0	1	high	17	1	
lua_atpanic	L1	0x4200d0	-39296	0x4200d0	1	high	15	1	
lua_call	L1	0x4211a0	-34992	0x4211a0	1	high	15	1	
lua_checkstack	L1	0x41ffc0	-39568	0x41ffc0	1	high	16	1	
lua_close	L1	0x429cb0	608	0x429cb0	1	high	21	1	g=[L+0x20], mainthread=[g+0xb0] + close loop
lua_concat	L1	0x421520	-34096	0x421520	1	high	21	1	
lua_createtable	L3	0x420d20	-36144	0x420d20	1	high	93	1	no index2adr + tab_new call + push type 5
lua_dump	L1	0x421320	-34608	0x421320	1	high	14	1	
lua_equal	L1	0x4204a0	-38320	0x4204a0	1	high	64	1	
lua_error	L1	0x4214c0	-34192	0x4214c0	1	high	20	1	
lua_gc	L1	0x421370	-34528	0x421370	1	high	14	1	switch what<=8 + g->gc fields
lua_getfenv	L1	0x420df0	-35936	0x420df0	1	high	15	1	
lua_getfield	L1	0x420c20	-36400	0x420c20	1	high	94	1	
lua_getfuncchunkname	L0	0x4217d0	-33408	0x4217d0	1	high	14	1	
lua_getmetatable	L1	0x420d90	-36032	0x420d90	1	high	16	1	
lua_getstack	L1	0x4221d0	-30848	0x4221d0	1	high	16	1	
lua_gettable	L1	0x420bf0	-36448	0x420bf0	1	high	16	1	index2adr + tail jmp meta_tget + top-0x10
lua_gettop	L1	0x420140	-39184	0x420140	1	high	16	1	mov [rdi+top] - [rdi+base], sar 4
lua_getupvalue	L1	0x421650	-33792	0x421650	1	high	14	1	
lua_insert	L0	0x420210	-38976	0x420210	1	high	24	1	
lua_iscfunction	L1	0x420390	-38592	0x420390	1	high	24	1	
lua_isnumber	L1	0x4203c0	-38544	0x4203c0	1	high	32	1	
lua_isstring	L0	0x420420	-38448	0x420420	1	high	30	1	
lua_lessthan	L1	0x420500	-38224	0x420500	1	high	63	1	
lua_load	L1	0x4212b0	-34720	0x4212b0	1	high	15	1	
lua_newindex	L1	0x420e60	-35824	0x420e60	1	high	23	1	alias of lua_settable
lua_newstate	L3	0x429a50	0	0x429a50	1	high	14	1	luaL_openlibs caller intersection + indirect alloc through rdi
lua_newthread	L3	0x4200f0	-39264	0x4200f0	1	high	15	1	state_new call + push type 8 + top += 0x10
lua_newuserdata	L2	0x4215c0	-33936	0x4215c0	1	high	21	1	
lua_next	L1	0x4214e0	-34160	0x4214e0	1	high	23	1	callgraph -> luaH_next + top adjust
lua_objlen	L1	0x4206f0	-37728	0x4206f0	1	high	16	1	
lua_pcall	L1	0x421200	-34896	0x421200	1	high	14	1	test ecx + lea f_call->luaD_call + call luaD_pcall + LUA_MULTRET
lua_pushboolean	L1	0x420b80	-36560	0x420b80	1	high	15	1	
lua_pushcclosure	L1	0x420ab0	-36768	0x420ab0	1	high	13	1	
lua_pushfstring	L1	0x4209c0	-37008	0x4209c0	1	high	16	1	
lua_pushinteger	L1	0x420880	-37328	0x420880	1	high	12	1	
lua_pushlightuserdata	L1	0x420ba0	-36528	0x420ba0	1	high	11	1	
lua_pushlstring	L0	0x4208b0	-37280	0x4208b0	1	high	94	1	
lua_pushnil	L1	0x420840	-37392	0x420840	1	high	21	1	
lua_pushnumber	L1	0x420860	-37360	0x420860	1	high	24	1	
lua_pushstring	L1	0x420920	-37168	0x420920	1	high	22	1	luaL_openlibs 2nd call target + strlen PLT + tail jmp
lua_pushthread	L1	0x420bc0	-36496	0x420bc0	1	high	11	1	
lua_pushvalue	L3	0x420320	-38704	0x420320	1	high	15	1	index2adr + copy 16B to top + top += 0x10
lua_pushvfstring	L1	0x420970	-37088	0x420970	1	high	13	1	
lua_rawequal	L1	0x420450	-38400	0x420450	1	high	14	1	
lua_rawget	L1	0x420cb0	-36256	0x420cb0	1	high	24	1	
lua_rawgeti	L1	0x420ce0	-36208	0x420ce0	1	high	16	1	
lua_rawset	L1	0x420f20	-35632	0x420f20	1	high	16	1	
lua_rawseti	L1	0x420fa0	-35504	0x420fa0	1	high	14	1	
lua_remove	L0	0x4201c0	-39056	0x4201c0	1	high	23	1	
lua_replace	L1	0x420250	-38912	0x420250	1	high	16	1	
lua_resume	L1	0x4239f0	-24672	0x4239f0	1	high	16	1	
lua_setfenv	L1	0x421100	-35152	0x421100	1	high	22	1	
lua_setfield	L1	0x420e90	-35776	0x420e90	1	high	93	1	
lua_setfuncchunkname	L0	0x421770	-33504	0x421770	1	high	14	1	
lua_setmetatable	L1	0x421020	-35376	0x421020	1	high	24	1	
lua_settable	L1	0x420e60	-35824	0x420e60	1	high	23	1	index2adr + meta_tset + top -= 0x20
lua_settop	L3	0x420160	-39152	0x420160	1	high	15	1	adjacent lua_gettop + test esi / negative idx / top-base adjust
lua_setupvalue	L1	0x4216c0	-33680	0x4216c0	1	high	14	1	
lua_status	L1	0x421360	-34544	0x421360	1	high	9	1	
lua_toboolean	L1	0x420610	-37952	0x420610	1	high	16	1	
lua_tocfunction	L1	0x420760	-37616	0x420760	1	high	31	1	
lua_tointeger	L1	0x4205b0	-38048	0x4205b0	1	high	46	1	
lua_tolstring	L1	0x420650	-37888	0x420650	1	high	22	1	
lua_tonumber	L1	0x420550	-38144	0x420550	1	high	46	1	
lua_topointer	L0	0x4207e0	-37488	0x4207e0	1	high	15	1	
lua_tostring	L1	0x420650	-37888	0x420650	1	high	22	1	alias of lua_tolstring (len-out + type 4)
lua_tothread	L1	0x4207c0	-37520	0x4207c0	1	high	16	1	
lua_touserdata	L1	0x420790	-37568	0x420790	1	high	15	1	
lua_type	L1	0x420350	-38656	0x420350	1	high	31	1	index2adr + niltv cmp + type load / LUA_TNONE
lua_typename	L1	0x420370	-38624	0x420370	1	high	16	1	
lua_xmove	L1	0x420060	-39408	0x420060	1	high	16	1	
lua_yield	L1	0x423ac0	-24464	0x423ac0	1	high	24	1	
luaopen_base	L1	0x435a50	49152	0x435a50	1	high	13	1	landmark Lua 5.1 + collectgarbage table cross-check
luaopen_io	L1	0x430c60	29200	0x430c60	1	high	15	1	
