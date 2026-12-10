# 失败归因与 rescue（当前 13 条）

baseline b5a0b70 的 19 条失败中 6 条已由 L1 口径修复（lua_concat/pushcclosure/pushlightuserdata/pushnil/pushnumber/pushthread）；以下是当前仍失败的 13 条。

| name | tier | 主因 | rescue | 当前原因 |
|---|---|---|---|---|
| luaL_checkboolean | B | 参考缺失 | kilk_patch_only | 参考实现中没有该函数（宏/内联/缺失） |
| luaL_gsub | B | L1 无命中 | dynamic_trace | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| luaL_optboolean | C2 | 参考缺失 | kilk_patch_only | 参考实现中没有该函数（宏/内联/缺失） |
| lua_error | B | L1 训练侧非唯一/越界 | dynamic_trace | L1: 训练侧模式命中越出原函数; L2: 切段后无 5..16 条指令且非通配≥5 的窗口; L3: 无 A/回归锚 |
| lua_getfuncchunkname | M | 参考缺失 | manual_re | 参考实现中没有该函数（宏/内联/缺失） |
| lua_getinfo | B | L1 无命中 | manual_re | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_insert | C1 | L1 训练侧非唯一/越界 | size_equal | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_isstring | C2 | L1 训练侧非唯一/越界 | manual_re | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_pushlstring | B | L1 训练侧非唯一/越界 | size_equal | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_pushvfstring | B | L1 无命中 | dynamic_trace | L1: 目标侧无命中; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_remove | C1 | L1 训练侧非唯一/越界 | size_equal | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |
| lua_setfuncchunkname | M | 参考缺失 | manual_re | 参考实现中没有该函数（宏/内联/缺失） |
| lua_topointer | C1 | L1 训练侧非唯一/越界 | manual_re | L1: 训练侧模式命中越出原函数; L2: 窗口在目标侧无命中; L3: 无 A/回归锚 |

## rescue 计数

- manual_re: 5 (lua_getfuncchunkname, lua_getinfo, lua_isstring, lua_setfuncchunkname, lua_topointer)
- kilk_patch_only: 2 (luaL_checkboolean, luaL_optboolean)
- size_equal: 3 (lua_insert, lua_pushlstring, lua_remove)
- dynamic_trace: 3 (luaL_gsub, lua_error, lua_pushvfstring)

## 主因计数

- 参考缺失: 4
- L1 无命中: 3
- L1 训练侧非唯一/越界: 6
