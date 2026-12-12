# 24. 玩家控制台：玩家列表 / 发物品 / 踢人 / 物品目录（17h）

17h 在 `dstjit serve` 上增加玩家相关 API 与物品目录。Lua 单行来自分析师
笔记（`console-give-kick-exact.md` / `console-admin-research.md`），**逐字
照抄**，不自行改写语义；命令仍然通过 `cmd::send_line` 写 FIFO，回执从
`DSTJIT_<cluster>_<shard>.log` 的新增行读取。

## 通用规则

- 只解析**发送之后新出现**的日志行：发送前记录文件长度，之后用
  `run::read_new_lines` 按 offset 读取，旧回执不会当成本次结果。
- 等待回执超时 **3s**。
- 通道不存在 / 不是可写 FIFO → `409 {"error":"console channel not found","shard":"Master"}`。
- 超时 → `504 {"error":"no response from console","marker":"DSTJIT_PLAYERS"}`。
- 玩家记录统一带 `shard` 字段。

## GET `/api/players`

- 无参数或 `?shard=all`：对**当前在跑**的每个 shard 各发一次玩家列表串，
  合并结果；某个 shard 通道缺失/超时不会让整个请求失败，记入 `errors`。
- `?shard=Master`：只查单个 shard。

响应（跨 shard）：

```json
{
  "shards": ["Caves", "Master"],
  "players": [
    {"shard":"Master","userid":"KU_x","name":"Alice","prefab":"wilson","admin":false,"onworld":true}
  ],
  "errors": [{"shard":"Caves","error":"console channel not found"}]
}
```

单 shard 时额外带 `"shard":"Master"`。跨 shard 全部失败才返回 409
（body 带 `shards` 与 `errors`）。

发送的 Lua 单行：

```lua
print("DSTJIT_PLAYERS " .. (function() local t={} for _,v in ipairs(TheNet:GetClientTable() or {}) do if v.performance==nil then table.insert(t,{userid=v.userid,name=v.name,prefab=v.prefab,admin=v.admin and true or false,onworld=(UserToPlayer(v.userid)~=nil)}) end end return json.encode(t) end)())
```

## POST `/api/players/give`

```json
{"userid":"KU_x","prefab":"axe","count":1,"shard":"Master"}
```

- `userid` 必须匹配 `^KU_[A-Za-z0-9_]+$`；
- `prefab` 必须匹配 `^[a-z0-9_.-]+$`；
- `count` 1..64，缺省 1。
- 先做白名单校验，再把参数拼进分析师单行，防注入。
- `shard` 只是提示：后端先查该 shard 的 `GetClientTable` 是否含该
  userid；不含（或没传）就遍历其他在跑 shard，找到唯一命中者。
  - 命中 0 个 → `404 {"error":"player not found in any shard"}`；
  - 命中多个 → `409 {"error":"player found in multiple shards","shards":[...]}`；
  - 命令只发到命中的那个 shard，响应带实际 `"shard"`。
- 回执前缀 `DSTJIT_GIVE `，result 为 `OK` / `PARTIAL k/n` /
  `ERR_PLAYER` / `ERR_PREFAB` / `ERR_NOT_ITEM` / `ERR_FULL`。
- 响应：

```json
{"result":"OK","userid":"KU_x","prefab":"axe","count":1,"shard":"Caves"}
```

单件使用分析师笔记 1.3 的单行（保留 `ERR_FULL`）；`count > 1` 使用 1.4
的循环 `SpawnPrefab` + `inventory:GiveItem`，失败时 `it:Remove()`。
**不使用 `c_give`，也不用 `AllPlayers[userid]`。**

## POST `/api/players/kick`

```json
{"userid":"KU_x","shard":"Master"}
```

shard 解析规则与 give 相同；回执前缀 `DSTJIT_KICK `，result 为
`OK` / `ERR_PLAYER`。响应 `{"result":"OK","userid":"KU_x","shard":"Caves"}`。

使用的单行：

```lua
print("DSTJIT_KICK "..(function(u) if TheNet:GetClientTableForUser(u)==nil then return "ERR_PLAYER" end TheNet:Kick(u) return "OK" end)("KU_x"))
```

## GET `/api/items`

直接读 `artifacts/items_catalog.json`，返回：

```json
{"count": 3460, "items": [{"prefab":"axe","name_en":"Axe","name_zh":"斧头","icon":"axe","atlas":"inventoryimages","uv":[0.18,0.21,0.93,0.96]}]}
```

文件缺失或 JSON 非法 → 500，错误信息带具体路径，不返回空数组。
可用 `DSTJIT_ITEMS_CATALOG` 覆盖路径（测试用）。

## 物品目录生成

`tools/gen-item-catalog.py`：

1. 从 `data/databundles/images.zip` 读
   `images/inventoryimages.xml` + `inventoryimages{1,2,3,4}.xml`，取每个
   `<Element name="xxx.tex" u1 u2 v1 v2/>`，去 `.tex` 后缀并去重。
   这是“有物品栏图标 = 可发物品”的集合（本机 build 共 3460 条）。
2. `STRINGS.NAMES[UPPER(prefab)]` → 英文名；
   `scripts/languages/chinese_s.po` 的 msgid→msgstr → 中文名。
   缺映射回退 prefab 名。
3. 每条输出 `prefab / name_en / name_zh / icon / atlas / uv`，按 prefab 排序。
4. 默认 `--server-dir /home/jerry/source/dst-server`，输出
   `artifacts/items_catalog.json`；本批不出图标，`icon` 先留 key。

`tools/test-all.sh` 增加“生成物可重建”步骤：重新跑脚本并断言 JSON
非空且 items 数 > 1000（不比对内容）。

## 测试清单

`crates/dstjit-cli/tests/console_api.rs`：

- `players_aggregate_resolve_give_kick_and_errors`：两个 shard 不同玩家回执
  合并且带 shard；单 shard 查询；give 提示 shard 写错仍按玩家实际所在
  shard 发送；OK / PARTIAL / ERR_PLAYER；kick OK / ERR_PLAYER；玩家不存在
  404；同一 userid 在两个 shard 409；非法 userid/prefab/count 400。
- `players_aggregate_reports_missing_channel`：一个 shard 缺通道，另一个
  正常返回且 `errors` 有记录。
- `players_timeout_returns_504`：读 FIFO 但不回日志的假进程，3s 后 504。
- `items_api_reads_catalog_and_reports_missing`：env 覆盖目录正常返回、
  缺失路径 500、默认产物 count > 1000。
