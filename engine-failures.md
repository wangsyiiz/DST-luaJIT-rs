# 失败归因与 rescue（自底向上后：13 → 2）

baseline b5a0b70 的 13 条失败中，11 条已被“叶子锚 → 调用者收敛”与语义形状修复；当前只剩 2 条。

## 13 条基线失败与 rescue

| name | tier | rescue | 当前状态 | 依据/原因 |
|---|---|---|---|---|
| lua_getfuncchunkname | M | manual_re | resolved L0 0x4217d0 | index2adr + type=6/C 标志 + proto source 0x78/cmovne |
| lua_getinfo | B | manual_re | **仍失败** | L1 0 命中；L2 无窗口；L3 无锚（分析师也只给检索法） |
| lua_isstring | C2 | manual_re | resolved L0 0x420420 | index2adr → sub 3 / cmp 1 / setbe |
| lua_setfuncchunkname | M | manual_re | resolved L0 0x421770 | 同守卫 + luaS_newlstr + 写 source helper |
| lua_topointer | C1 | manual_re | resolved L0 0x4207e0 | index2adr + type {7,2,5,6,8} + 尾调 lua_touserdata |
| luaL_checkboolean | B | kilk_patch_only | resolved L1 0x435590 | tag_error + lua_toboolean 的共同调用者 |
| luaL_optboolean | C2 | kilk_patch_only | **仍失败** | Klei 扩展；checkboolean 调用者集合只剩自环，参考实现无此函数 |
| lua_insert | C1 | size_equal | resolved L0 0x420210 | index2adr + 上搬 [rdx-0x10]→[rdx+0x10] |
| lua_pushlstring | B | size_equal | resolved L0 0x4208b0 | GC 门 + luaS_newlstr + tt=4 + top+=16 |
| lua_remove | C1 | size_equal | resolved L0 0x4201c0 | index2adr + 下搬 → [rax-0x20] + top-=16 |
| luaL_gsub | B | dynamic_trace | resolved L1 0x4384c0 | 同时调用 buffinit + addlstring + pushresult（唯一） |
| lua_error | B | dynamic_trace | resolved L1 0x4214c0 | luaG_errormsg 调用者 ∩ luaL_error callee，最短 |
| lua_pushvfstring | B | dynamic_trace | resolved L1 0x420970 | luaO_pushvfstring 调用者 ∩ luaL_error callee（含 tail-jmp） |

## rescue 计数（13 条基线）

- manual_re: 5（lua_getfuncchunkname, lua_getinfo, lua_isstring, lua_setfuncchunkname, lua_topointer）
- kilk_patch_only: 2（luaL_checkboolean, luaL_optboolean）
- size_equal: 3（lua_insert, lua_pushlstring, lua_remove）
- dynamic_trace: 3（luaL_gsub, lua_error, lua_pushvfstring）

## 当前剩余 2 条

- `luaL_optboolean`：kilk_patch_only（Klei 源码/参考实现缺失；checkboolean 已认到，但调用者集合无独立薄封装）
- `lua_getinfo`：manual_re（允许失败；需要人工按 luaO_chunkid 字段写入法反查）
