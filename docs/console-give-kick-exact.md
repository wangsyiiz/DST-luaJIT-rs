前提已定：前端先选玩家，所以调用时 `userid` 已知。下面每条都是**单行**、可直接写进 FIFO（专服 stdin 读的是整行 Lua chunk，不能带换行）。

---

## 1 给物品：两个候选写法都是错的，正确的是第三条

### 1.1 `AllPlayers["KU_x"]:GiveItem(...)` —— 会 `attempt to index a nil value`

`AllPlayers` 是**数组**，不是以 userid 为键的表：
- 全仓所有用法都是 `ipairs(AllPlayers)`（`consolecommands.lua:292`）或 `pairs`（`:1056`）；
- 脚本里**没有任何** `AllPlayers[...] = ...` 的赋值点 ⇒ 它由引擎维护，索引是 1..n（进世界顺序）。

所以 `AllPlayers["KU_x"]` 恒为 nil。**玩家 id → 实体必须走 `UserToPlayer(userid)`**（`usercommands.lua:669-678`：`UserToClientID` 之后遍历 `AllPlayers` 比对 `player.userid`）**【源码读数】**。

### 1.2 `c_give("<prefab>", <n>, "<userid>")` —— 不报错，但发错人

```lua
-- consolecommands.lua:486
function c_give(prefab, count, dontselect)
    local MainCharacter = ConsoleCommandPlayer()      -- :487
```
第三个形参是 **`dontselect`（布尔）**，不是 userid；传字符串是"真值"，效果等于 `dontselect=true`。
而 `ConsoleCommandPlayer()`（`:2-4`）= `c_sel()` → `ThePlayer` → **`AllPlayers[1]`**；专服里前两个都是 nil ⇒ **永远发给第一个进服的玩家**。这条最危险：它不报错、看起来成功了。

### 1.3 正确的一行（单件）

```lua
local p=UserToPlayer("KU_xxxx") if not p then print("DSTJIT_GIVE ERR_PLAYER") else local it=SpawnPrefab("axe") if not it then print("DSTJIT_GIVE ERR_PREFAB") elseif not it.components.inventoryitem then it:Remove() print("DSTJIT_GIVE ERR_NOT_ITEM") else print("DSTJIT_GIVE "..(p.components.inventory:GiveItem(it) and "OK" or "ERR_FULL")) end end
```

### 1.4 正确的一行（数量 n，循环 Spawn + GiveItem）

```lua
local u,pf,n="KU_xxxx","axe",5 local p=UserToPlayer(u) local ok,c=0,n if not p then print("DSTJIT_GIVE ERR_PLAYER") else for i=1,c do local it=SpawnPrefab(pf) if not it then if i==1 then print("DSTJIT_GIVE ERR_PREFAB") end break end if not it.components.inventoryitem then it:Remove() if i==1 then print("DSTJIT_GIVE ERR_NOT_ITEM") end break end if p.components.inventory:GiveItem(it) then ok=ok+1 else it:Remove() end end print("DSTJIT_GIVE "..(ok==c and "OK" or ("PARTIAL "..ok.."/"..c))) end
```

要点：
- **必须循环**：`GiveItem` 一次只收一个实例；`c_give` 自己也是循环（`:491-505`）**【源码读数】**。
- 用 `SpawnPrefab` 不用 `DebugSpawn`：后者会顺带 `SetDebugEntity`（`:500`），后台调用不需要这个副作用。
- 失败时 `it:Remove()`：`SpawnPrefab` 已经造出实体，不给它就会掉在地上。

---

## 2 "命令已发出" vs "真的发到了"

**引擎在成功路径上不打任何日志**（`Inventory:GiveItem` 只有失败分支有 `print("Warning: Can't give item because it's not an inventory item.")`，`components/inventory.lua:1031`）**【源码读数】**。所以判据只能自己造：

1. **发出**：FIFO 写入成功 = 只代表"行进了 stdin"，不代表执行。
2. **执行了**：日志里出现我们的标记行 `DSTJIT_GIVE OK / PARTIAL / ERR_*`。这是唯一可靠信号。
3. **真到背包**：把标记做成**后置条件**而不是"我给过了"：
```lua
local it=SpawnPrefab("axe") p.components.inventory:GiveItem(it) local n=p.components.inventory:Has("axe",1) and 1 or 0 print("DSTJIT_GIVE_VERIFY "..n)
```
`Inventory:Has(prefab, amount)` 是现成接口；`GiveItem` 返回 true 时实体已挂在玩家身上（`inventoryitem.owner` 已设置，`:1051-1055`）。

**控制台执行路径的硬证据**（本机专服二进制内嵌的 Lua 片段，RVA `0x459d23` 附近原文）：
```lua
local function RemotePrint(...) ... print = RemotePrint   ExecuteConsoleCommand(lua)   print = oldprint end
```
即：控制台把整行当 **Lua chunk** 执行，并把 `print` 换成远程/本地输出；**没有回显返回值**的包装 ⇒ 一切结果都要我们 `print` 出来 **【实测：二进制字符串】**。这也是为什么上面每条都以 `print("DSTJIT_…")` 结尾。

失败表现：
| 情形 | 现象 | 判定 |
|---|---|---|
| userid 不在世界 | `UserToPlayer` = nil | `ERR_PLAYER` |
| prefab 拼错 | `SpawnPrefab` = nil（引擎会打一条 warning，但不含我们可用的关联） | `ERR_PREFAB` |
| 给的不是物品（生物/建筑） | `GiveItem` 打 "not an inventory item" 并返回 nil | `ERR_NOT_ITEM`（先判 `inventoryitem`） |
| 背包满 | `GiveItem` 不返回 true | `ERR_FULL` / `PARTIAL` |

---

## 3 踢人（已知 userid）

```lua
print("DSTJIT_KICK "..(function(u) if TheNet:GetClientTableForUser(u)==nil then return "ERR_PLAYER" end TheNet:Kick(u) return "OK" end)("KU_xxxx"))
```

- 引擎入口 **`TheNet:Kick(userid [, timeout])`**，第一参数是 **userid（`KU_…`）**，不是 session id；第二参数只用于"投票踢人"的宽限秒数，控制台直踢不传（`builtinusercommands.lua:153`：`TheNet:Kick(UserToClientID(params.user) or params.user, caller == nil and TUNING.VOTE_KICK_TIME or nil)`）**【源码读数】**。
- `c_kick` 不存在（只有内置 usercommand `kick`，需要走聊天/投票体系）**【源码读数】**。
- 引擎侧踢人日志文案我找不到 ⇒ 判据同样用**我们自己的标记 + 3 秒后复查玩家列表**（`TheNet:GetClientTable()` 里该 userid 消失）**【未找到 + 推断】**。

---

## 4 物品清单接口

### 4.1 形状（按你的）：
```json
{ "items": [ { "prefab": "axe", "name_en": "Axe", "name_zh": "斧头", "icon": "axe" } ] }
```
`icon` 给**图标 key**（= prefab 名），不要给 URL；前端按 key 取 `/icons/<key>.webp`（或 sprite sheet 的坐标）。

### 4.2 prefab 清单：**不要**遍历 `scripts/prefabs/*.lua`，用图集 XML

| 来源 | 数量 | 问题 |
|---|---|---|
| `scripts.zip!scripts/prefabs/*.lua` | **1624** | 混着生物/建筑/地形；**没有** mod 物品；判"能不能给"要靠运行时试 |
| **`images.zip!images/inventoryimages{0..4}.xml`** | **3460**（去重；1007+1024+1024+1024+386） | 只含**有物品栏图标的**东西 ⇒ 天然等于"可发的物品集合"，并且**顺手拿到图标坐标** |

实测（本机专服）**【实测】**：`<Element name="axe.tex" u1=… u2=… v1=… v2=…/>`，`axe / spear / torch / goldnugget / meatballs` 全在。
建议：**以图集 XML 为清单主源**，再可选跑一次运行时 `SpawnPrefab` 校验剔除少数"有图但不是 prefab"的条目（皮肤变体、`*_level0` 之类）。

### 4.3 中文名：两级映射，两份数据专服都自带

```
prefab  --(大写)-->  STRINGS.NAMES[UPPER(prefab)]  →  英文名  --(.po)-->  中文
                        strings.lua:1277 起的表（:1582 AXE = "Axe"）        languages/chinese_s.po
```
- `chinese_s.po` 在 `databundles/scripts.zip!scripts/languages/`，**89,233 条 msgid**，实测 `msgid "Axe"` → `msgstr "斧头"` **【实测】**。
- 注意 msgid 是**英文显示名**（"Axe"），不是 prefab（"axe"）；同名有多个上下文时取第一条。
- 缺 `STRINGS.NAMES` 条目（mod 物品常见）⇒ 退回 prefab 名。

### 4.4 图标：官方资源，可离线转换（已跑通，不需要社区数据集）

```
data/images/inventoryimages.tex            + images.zip!images/inventoryimages{0..4}.xml   （坐标）
data/images/inventoryimages1..4.tex        （其余 4 张图集，images.zip 里也有）
```
- 格式实测：**KTEX = `KTEX` 魔数 + 128 字节头 + 裸 DXT5(BC3) mip 链**（2048² 十二级链 = 5,592,432 B；文件 5,592,560 B；差正好 128）。
- 转换：拼 124 字节 DDS 头（FourCC `DXT5`、mips=12）后直接喂 Pillow（本机 PIL 13 可读），实测 `axe.tex` 切出 **63×63** RGBA 图标。
- 建议产物：5 张 PNG → 缩到 64×64 → 打 **webp sprite sheet**（3460 个 ≈ 4–8 MB），前端用坐标定位；别存 3460 个独立文件。

---

## 5 一句话结论

```
结论：已知 userid 时唯一正确形式是 UserToPlayer(userid) + SpawnPrefab + inventory:GiveItem（数量要循环），
      AllPlayers[userid] 和 c_give(pf,n,userid) 都是错的前者崩、后者静默发错人；成功判据只能是自己的 print 标记。
适用：官方专服（控制台=整行 Lua chunk，print 被重定向到日志），本 build 实测。
失效后：若控制台不再把行当 chunk（比如被换成 argv 式命令），改为注入后调 ExecuteConsoleCommand(lua)；
      若 GiveItem 语义变化，用 inventory:Has(prefab,n) 的后置断言兜底。
```
