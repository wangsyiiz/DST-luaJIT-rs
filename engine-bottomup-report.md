# 自底向上前后对照

- baseline `e6089fe`：resolved 91/104
- 当前（叶子锚 + 调用者收敛）：resolved 102/104
- 新增：11 条；已 resolved 的 rva 被改动：0 条；丢失：0 条

## 因顺序/叶子锚新增的条目

| name | tier | how | rva |
|---|---|---|---:|
| luaL_checkboolean | B | L1 | 0x435590 |
| luaL_gsub | B | L1 | 0x4384c0 |
| lua_error | B | L1 | 0x4214c0 |
| lua_getfuncchunkname | M | L0 | 0x4217d0 |
| lua_insert | C1 | L0 | 0x420210 |
| lua_isstring | C2 | L0 | 0x420420 |
| lua_pushlstring | B | L0 | 0x4208b0 |
| lua_pushvfstring | B | L1 | 0x420970 |
| lua_remove | C1 | L0 | 0x4201c0 |
| lua_setfuncchunkname | M | L0 | 0x421770 |
| lua_topointer | C1 | L0 | 0x4207e0 |

## 20 条回归

- mismatch: 0 []

## size-equal 默认

- A strict（`--strict`）与 B default（size-equal）均 resolved=102/104、C2=30/31、回归 0 mismatch。
- 两份 symbols 逐字段相同；默认开启 size-equal 未改动任何已 resolved rva。
