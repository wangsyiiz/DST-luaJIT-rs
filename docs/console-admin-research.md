目标：给 Web 控制台做「角色控制台」（玩家列表 / 发物品 / 踢人）。证据等级标注：**【源码读数】**=官方 Lua 源码行号；**【实测】**=本机跑出来的数字/像素；**【推断】**=由代码推出但未真机验证；**【未找到】**=查无实据。

---

## 0 四问结论速览

| 问 | 结论 | 等级 |
|---|---|---|
| 玩家列表 | 用 `TheNet:GetClientTable()`（有 admin 位）；`c_listallplayers()` **没有** admin 字段；最稳是让 Lua 把表 `json.encode` 后打一行前缀日志 | 源码读数 + 推断 |
| 发物品 | **不要用 `c_give`**（专服里它发给 `AllPlayers[1]`）；用 `UserToPlayer(userid)` + `SpawnPrefab` + `inventory:GiveItem` | 源码读数 |
| 踢人 | `TheNet:Kick(userid)`，参数是 **userid（KU_…）** 不是 session id；`c_kick` 不存在（只有内置 usercommand `kick`） | 源码读数 |
| 物品与图标 | prefab 名 **1624** 个在 `databundles/scripts.zip!scripts/prefabs/*.lua`；中文在 `scripts/languages/chinese_s.po`（89,233 条，`Axe`→`斧头`）；图标在 `images/inventoryimages.tex` + `images.zip!images/inventoryimages*.xml`，**已实测可离线切图**（KTEX=128 字节头+DXT5，PIL 直读，axe 切出 63×63） | 实测 |

---

## 1 当前玩家列表

### 1.1 三条路的差别（源码读数）

```lua
-- consolecommands.lua:291
function c_listallplayers()
    for i, v in ipairs(AllPlayers) do
        print(string.format("[%d] (%s) %s <%s>", i, v.userid, v.name, v.prefab))
    end
end
```
输出形如 `[1] (KU_xxxxxxxx) Alice <wilson>` —— **只有 4 段，没有 admin**，且 `AllPlayers` 是引擎维护的实体表（脚本里没有任何赋值点）。

```lua
-- consolecommands.lua:278
function c_listplayers()
    local isdedicated = not TheNet:GetServerIsClientHosted()
    local index = 1
    for i, v in ipairs(TheNet:GetClientTable() or {}) do
        if not isdedicated or v.performance == nil then
            print(string.format("%s[%d] (%s) %s <%s>", v.admin and "*" or " ", index, v.userid, v.name, v.prefab))
            index = index + 1
        end
    end
end
```
输出形如 `*[1] (KU_xxx) Alice <wilson>`（admin 有 `*`，非 admin 是**前导空格**）。
`TheNet:GetClientTable()` 的条目字段在本仓库被用到的有：`admin` / `userid` / `name` / `prefab` / `performance`（`consolecommands.lua:282-286`）。专服过滤 `performance ~= nil` 的条目（那是"服务器自己"之类的占位）。

⇒ **想要「userid / 昵称 / 角色 / 是否 admin」四件齐全，只能走 `GetClientTable()`；`c_listallplayers` 缺 admin，不建议解析它。**

### 1.2 比解析日志更稳：让 Lua 直接吐一行 JSON（推荐）

```lua
-- 走 GetClientTable（含 admin），输出一行带前缀的 JSON，方便 grep
local function dstjit_playerlist_json()
    local t = {}
    for _, v in ipairs(TheNet:GetClientTable() or {}) do
        if v.performance == nil then          -- 专服：滤掉非玩家条目
            table.insert(t, {
                userid  = v.userid,
                name    = v.name,
                prefab  = v.prefab,
                admin   = v.admin and true or false,
                -- 可选：实体是否真在世界里
                onworld = (UserToPlayer(v.userid) ~= nil),
            })
        end
    end
    return json.encode(t)
end
print("DSTJIT_PLAYERS " .. dstjit_playerlist_json())
```
- `json.encode` 在脚本环境里可用（`craftingmenuprofile.lua:41` 就是这么用的）**【源码读数】**。
- `print` 落到进程 stdout → 我们的 `DSTJIT_<cluster>_<shard>.log` 里能 grep 到 `DSTJIT_PLAYERS [...]` **【推断，需一次冒烟确认】**。
- `UserToPlayer` = `UserToClientID` → `AllPlayers` 里按 `player.userid` 匹配（`usercommands.lua:669-678`）**【源码读数】**，用来区分"在客户端表里但还没进世界"。

**要落文件**（不吃 stdout）就用沙箱内的持久化接口：
```lua
TheSim:SetPersistentString("dstjit_players.json", json.encode(t), false)
```
`SetPersistentString` 在 `cookbookdata.lua:21`、`craftingmenuprofile.lua:41`、`custompresets.lua:106` 被使用 **【源码读数】**；它写的是存档目录下的沙箱路径，不需要 `io`（`io` 在 mod 环境里不可靠）。

### 1.3 解析日志的兜底正则

如果只能读日志：`^\*?\[(\d+)\] \((KU_[A-Za-z0-9_]+)\) (.*) <([a-z0-9_]+)>$`（注意非 admin 行有**前导空格**、昵称含空格的贪婪匹配要用 `<` 收尾）。**不要**拿 `c_listallplayers` 的格式来判断 admin——它没有这个字段。

---

## 2 给指定玩家发物品

### 2.1 `c_give` 在专服里的陷阱（源码读数）

```lua
-- consolecommands.lua:2
function ConsoleCommandPlayer()
    return (c_sel() ~= nil and c_sel():HasTag("player") and c_sel()) or ThePlayer or AllPlayers[1]
end
-- consolecommands.lua:486
function c_give(prefab, count, dontselect)
    local MainCharacter = ConsoleCommandPlayer()
    prefab = string.lower(prefab)
    ...
        local inst = DebugSpawn(prefab)
        ...
        MainCharacter.components.inventory:GiveItem(inst)
```
专服里 `c_sel()` 与 `ThePlayer` 都是 nil ⇒ **`c_give` 永远发给 `AllPlayers[1]`**，也就是"当前列表里的第一个玩家"，不是你要的那个人。`c_give` 也没有 target 参数。

### 2.2 正解（照抄即可）

```lua
-- dstjit cmd: give <userid> <prefab> [count]
local function dstjit_give(userid, prefab, count)
    local p = UserToPlayer(userid)
    if p == nil then return "ERR_PLAYER" end
    local n, ok = tonumber(count) or 1, 0
    for _ = 1, n do
        local inst = SpawnPrefab(string.lower(prefab))
        if inst == nil then return "ERR_PREFAB" end
        if inst.components.inventoryitem == nil then inst:Remove(); return "ERR_NOT_ITEM" end
        if p.components.inventory:GiveItem(inst) then ok = ok + 1 else inst:Remove() end
    end
    return ok == n and "OK" or ("PARTIAL "..ok.."/"..n)
end
print("DSTJIT_GIVE " .. dstjit_give("KU_xxxxx", "axe", 1))
```
依据：`SpawnPrefab(prefab)` 是标准工厂；`Inventory:GiveItem(inst, slot, src_pos)`（`components/inventory.lua:1029`）**第一步就检查 `inst.components.inventoryitem`**，不是可入库物品会打印 `"Warning: Can't give item because it's not an inventory item."` 并 `return`（nil）**【源码读数】**。成功路径 `return true`。

> 用 `SpawnPrefab` 而不是 `c_give` 里的 `DebugSpawn`：后者会顺带改 `SetDebugEntity`（控制台选中态），我们后台调用不需要副作用。

### 2.3 失败情形与判定

| 情形 | 表现 | 判定方式 |
|---|---|---|
| 玩家不在世界 | `UserToPlayer` 返回 nil（`UserToPlayer` 只遍历 `AllPlayers`） | 先查 1.2 的 `onworld` |
| prefab 不存在 | `SpawnPrefab` 返回 nil（并打引擎告警） | 返回 `ERR_PREFAB` |
| 不是可入库物品（建筑/生物） | `GiveItem` 打印 Warning 并返回 nil | `ERR_NOT_ITEM`（先判 `inventoryitem`） |
| 背包满 | `GiveItem` 不返回 true | `PARTIAL`/失败；可改为"给失败就丢地上" `inst.Transform:SetPosition(p:GetPosition():Get())` |
| 成功 | `GiveItem` 返回 true | 回执 `OK n/n` |

**回执要自己造**（`print("DSTJIT_GIVE …")`），不要靠引擎日志——引擎侧成功路径没有固定文案。

---

## 3 踢人

```lua
-- 内置 usercommand 的实体（builtinusercommands.lua:127-156）
AddUserCommand("kick", { permission = COMMAND_PERMISSION.MODERATOR, params = {"user"}, vote = true, ...
    localfn = function(params, caller)
        if params.user ~= nil then
            TheNet:Kick(UserToClientID(params.user) or params.user, caller == nil and TUNING.VOTE_KICK_TIME or nil)
        end
    end })
```
- **`c_kick` 不存在**（我 grep 过 `consolecommands.lua` / `usercommands.lua`，只有 `builtinusercommands` 里的 `kick` 用户命令）**【源码读数】**。
- 引擎调用是 **`TheNet:Kick(userid [, timeout])`**：第一个参数是 **userid（`KU_…`）**，不是 session id；第二参数是"投票踢人时给的宽限秒数"，控制台直接踢不需要传。
- 同族还有 `TheNet:Ban(userid)`（同文件 ban 命令的 localfn 里用）**【源码读数】**。
- 还能在 `networking.lua:187` 看到同样的用法（`VerifySpawnNewPlayerOnServerRequest` 里拒绝入场的场景）。

**可直接照抄的命令串**：
```lua
local function dstjit_kick(userid)
    local p = UserToPlayer(userid)
    if p == nil and TheNet:GetClientTableForUser(userid) == nil then return "ERR_PLAYER" end
    TheNet:Kick(userid)
    return "OK"
end
print("DSTJIT_KICK " .. dstjit_kick("KU_xxxxx"))
```
- 客户端表现：被断开回主菜单（网络层行为）**【推断，未真机验证】**。
- 日志确认：引擎侧的踢人日志文案我**没找到**（`strings.lua` 里没有对应条目）**【未找到】** ⇒ **用我们自己的 `DSTJIT_KICK OK` 回执 + 3 秒后复查 1.2 的玩家列表**作为唯一可靠判据（列表里 `userid` 消失即成功）。

---

## 4 物品清单与图标（关键项，已实测）

### 4.1 prefab 名清单

```
~/source/dst-server/data/databundles/scripts.zip → scripts/prefabs/*.lua  = 1624 个
```
**【实测】**（`zipfile.namelist()` 计数：总条目 4112，其中 `scripts/prefabs/*.lua` 1624）。
注意这 1624 个里**混着非物品**（生物、建筑、地形）。判"是不是可给物品"的可靠办法不是看文件名，而是运行时：
```lua
-- 生成"可入库物品"清单（一次性，结果落盘）
local out = {}
for name in pairs(PrefabList) do                      -- 若环境无 PrefabList，退化用文件名清单
    local ok, inst = pcall(SpawnPrefab, name)
    if ok and inst then
        if inst.components.inventoryitem ~= nil then table.insert(out, name) end
        inst:Remove()
    end
end
TheSim:SetPersistentString("dstjit_items.json", json.encode(out), false)
```
（`SpawnPrefab` + `Remove` 会真的短暂造实体，建议只在世界启动后跑一次；`PrefabList` 是否暴露在脚本环境我未验证 **【未找到】**，退化方案是用 1624 个文件名的交集去筛。）

### 4.2 中文名

两级映射，**两份数据都在专服里**：

```lua
-- 第 1 级：prefab -> 英文名（strings.lua:1277 起 STRINGS.NAMES 表，:1582 AXE = "Axe"）
local en = STRINGS.NAMES[string.upper(prefab)]        -- 注意 key 是【大写 prefab】
-- 第 2 级：英文名 -> 中文（languages/chinese_s.po）
```
- `scripts/languages/chinese_s.po` **89,233 条 msgid**，实测 `msgid "Axe"` → `msgstr "斧头"` **【实测】**。
- 语言包在 **`databundles/scripts.zip` 里的 `scripts/languages/chinese_s.po`**（15 个语言文件）**【实测】**。
- 要点：`.po` 的 msgid 是**英文显示名**（"Axe"），不是 prefab 名（"axe"）；同名会出现在多个上下文（`Axe` 出现 2 次），取第一条即可，冲突时优先 `Name` 上下文。
- 缺 `STRINGS.NAMES` 条目的 prefab（mod 物品常见）→ 退回用 prefab 名本身。

### 4.3 图标（**已跑通，可离线**）

资产位置 **【实测】**：
```
data/images/inventoryimages.tex                                    （已解开的图集 0）
data/databundles/images.zip → images/inventoryimages.xml            （图集 0 的坐标表）
                             images/inventoryimages{1,2,3,4}.xml/.tex （其余 4 张）
```
坐标表格式（`images/inventoryimages.xml` 第一行）：
```xml
<Atlas><Texture filename="inventoryimages.tex" />
<Elements><Element name="axe.tex" u1="0.1877" u2="0.2185" v1="0.9377" v2="0.9685" /> ...</Elements></Atlas>
```

`.tex` 格式与离线转换（**我实际跑过**）：
- 容器 = **KTEX**：4 字节魔数 `KTEX` + **128 字节头** + **裸 DXT5(BC3) mip 链**。
  验证：2048² 的 12 级 DXT5 mip 链 = **5,592,432** 字节，文件 5,592,560，差正好 **128** **【实测】**。
- 转换：拼一个标准 DDS 头（`DDS ` + 124 + `DXT5` + mips=12）后直接喂 Pillow（本机 `PIL 13.0.0` 可读 DXT5）**【实测】**：
```python
import struct, io
from PIL import Image
raw = open('images/inventoryimages.tex','rb').read()
hdr  = b'DDS ' + struct.pack('<I',124) + struct.pack('<I',0x1|0x2|0x4|0x1000|0x80000)
hdr += struct.pack('<II',2048,2048) + struct.pack('<I',2048*2048) + struct.pack('<I',0) + struct.pack('<I',12)
hdr += b'\0'*44 + struct.pack('<I',32) + struct.pack('<I',4) + b'DXT5' + b'\0'*8 + b'\0'*20
im = Image.open(io.BytesIO(hdr + raw[128:])); im.load()          # → 2048×2048 RGBA
```
- 切图：按 XML 的 `u1,u2,v1,v2` × 2048 取 box。实测 `axe.tex` → **63×63** 像素图标 **【实测】**（`/tmp/axe_icon.png`）。
- 尺寸规律：绝大多数图标 63×63，是"32px 显示 + 描边"的原图；Web 端直接 `<img>` 缩放即可。
- 现成工具：Klei 官方 `ktech` 未公开发布；社区有 Python/Go 移植。**我们不需要它** —— 上面的 20 行足够，且已经验证。

### 4.4 两种方案代价对比

| 方案 | 工作量 | 产物体积 | 风险 |
|---|---|---|---|
| A：只做 prefab + 中文名 | 半天（解析 1624 文件名 + 解析 .po 89k 条 + 生成 JSON） | ≈200 KB JSON | 无。中文名偶有缺（mod 物品），退回显示 prefab |
| B：A + 图标 | **+1 天**（解 KTEX→PNG 已在上面跑通；批量切 5 张图集 → 数千张小图 → 可选打 sprite sheet） | 全量 PNG ≈ 40–80 MB；**打 sprite+webp 后 ≈ 4–8 MB** | 需处理图集版本变更（新版本会换图集）；版权上属于游戏资产，只在控制台内部用 |

**建议**：先上 A（当天可用），图标作为第二批；图标用 **webp sprite + CSS 定位**（一次请求拿全部），别用几千个独立 PNG。

---

## 5 上游做法参考

- `DontStarveLuaJIT2` 的 Lua 插件只用 `_G.AllPlayers` 做粗判（`plugin_save_fork/scripts/fork_save.lua:81`：`if #_G.AllPlayers <= 0 then`；`plugin_sim_lagcomp/scripts/lag_compensation.lua` 也遍历它）**【源码读数】**。它**没有**做成"按 userid 发物品/踢人"的对外接口，也没做玩家列表序列化 ⇒ 这部分没有可抄的实现，但印证了 `AllPlayers` 在 Lua 侧是可用的全局表。
- 社区 DST Web 面板类项目的具体实现**我没有本地证据，不臆测**【未找到】。可借鉴的通用坑（由本仓源码推出的）：① 用 `c_give` 会误发给 `AllPlayers[1]`；② 控制台日志格式随版本改（`c_listplayers` 与 `c_listallplayers` 就不是一套）；③ 踢人参数是 userid 不是 session id。

---

## 6 给 `dstjit cmd` 的三条命令串（直接落）

```lua
-- 1) 玩家列表（一行 JSON，带 admin/onworld）
print("DSTJIT_PLAYERS " .. (function() local t={} for _,v in ipairs(TheNet:GetClientTable() or {}) do if v.performance==nil then table.insert(t,{userid=v.userid,name=v.name,prefab=v.prefab,admin=v.admin and true or false,onworld=(UserToPlayer(v.userid)~=nil)}) end end return json.encode(t) end)())

-- 2) 发物品
print("DSTJIT_GIVE " .. (function(u,pf,n) local p=UserToPlayer(u) if not p then return "ERR_PLAYER" end n=tonumber(n) or 1 local ok=0 for _=1,n do local it=SpawnPrefab(string.lower(pf)) if not it then return "ERR_PREFAB" end if not it.components.inventoryitem then it:Remove() return "ERR_NOT_ITEM" end if p.components.inventory:GiveItem(it) then ok=ok+1 else it:Remove() end end return ok==n and "OK" or ("PARTIAL "..ok.."/"..n) end)("KU_xxxx","axe",1))

-- 3) 踢人
print("DSTJIT_KICK " .. (function(u) if TheNet:GetClientTableForUser(u)==nil then return "ERR_PLAYER" end TheNet:Kick(u) return "OK" end)("KU_xxxx"))
```

---

## 7 证据等级汇总

```
【源码读数】consolecommands.lua:2/278/291/486、usercommands.lua:669、components/inventory.lua:1029、
           builtinusercommands.lua:127-156、networking.lua:187、strings.lua:1277/1582、craftingmenuprofile.lua:41
【实测】   scripts.zip: prefabs 1624 / languages 15 / chinese_s.po msgid 89,233 且 Axe→斧头；
           inventoryimages.tex = KTEX+128 头 + DXT5 12 级链（5,592,432 + 128 = 5,592,560）；PIL 13 可解；axe 切出 63×63
【推断】   print() 落到 DSTJIT_*.log；客户端被踢回主菜单
【未找到】 引擎踢人日志文案；PrefabList 是否暴露在脚本环境；社区 Web 面板的具体实现
```
