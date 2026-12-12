# 28. 存档上传与模组配置项

本单扩展 `dstjit serve` 的两项 Web 独占能力：

1. `POST /api/saves/upload`：上传一个 cluster 目录 zip 到 `--saves-root`。
2. `GET/PUT /api/saves/{cluster}/mods...`：读取/修改整个存档所有 shard 的
   `modoverrides.lua`，包括模组启用状态与 `configuration_options`。

模组安装/删除仍走原有的 `/api/mods`，本单不改其结构。

## 依赖

新增 `zip = 9.9.0`（`default-features = false`, `features = ["deflate"]`），
用于解析上传包与生成测试 zip；不引入外部压缩工具。

## 1. 存档上传

### 请求

```http
POST /api/saves/upload?overwrite=0
Content-Type: multipart/form-data; boundary=...

--...
Content-Disposition: form-data; name="file"; filename="Cluster_MySave.zip"
Content-Type: application/zip

<zip bytes>
--...--
```

- 只读取字段名 `file` 的第一个文件；其他字段忽略。
- `overwrite=1`（或 `true`）允许覆盖同名存档。
- 压缩包上限 **512 MB**；multipart 请求体上限另留 1 MB 余量。

### zip 结构

两种写法都接受：

```text
# 带顶层目录（cluster 名取顶层目录名）
Cluster_MySave/
  cluster.ini
  Master/
    server.ini
    save/
  Caves/
    server.ini

# 直接打包目录内容（cluster 名取上传文件名去掉 .zip）
cluster.ini
Master/
  server.ini
```

cluster 名规则：`^[A-Za-z0-9_.-]{1,64}$`，且不能是 `.` / `..`。

校验规则：

- zip 条目不得是绝对路径、不得包含 `..` 路径段、不得是符号链接；
- 条目数 ≤ **20000**；
- 解压后文件总量 ≤ **2 GB**（同时检查中央目录声明大小与实际解压字节）；
- 解压完成后必须存在 `cluster.ini`。

解压先落到 `--saves-root/.upload-<pid>-<ts>/tree`，成功后 `rename` 到
`--saves-root/<cluster>`。覆盖时先把原目录改名为
`<cluster>.bak.<UTC>`，再安装新目录；安装失败会尝试恢复备份。

### 响应

```json
{"cluster": "Cluster_MySave", "files": 42, "size_mb": 12.34}
```

- `files`：实际解压出的普通文件数（不含目录条目）。
- `size_mb`：解压后字节数换算为 MiB，保留两位小数。

### 错误码

| 状态 | 场景 |
| --- | --- |
| 400 | 缺 `file` 字段、空文件、zip 损坏、非法 cluster 名、`..`/绝对路径/符号链接、缺 `cluster.ini`、条目数或大小超限 |
| 409 | 目标存档已存在且未带 `overwrite=1` |
| 500 | 临时目录、重命名等本机 I/O 失败 |

## 2. 存档模组配置项

### `GET /api/saves/{cluster}/mods`

来源：

- master shard 的 `modoverrides.lua` 条目（整存档用到的模组，不按 shard 拆分）；
- `<install>/mods/<id>/modinfo.lua` 的 `configuration_options`；
- 各 shard 的 `modoverrides.lua` 用于一致性比对。

只用受限 Lua 表解析器读取 table / string / number / boolean / nil 与数组；
不执行 Lua，不支持函数或变量引用。以 master 的 overrides 为准列出条目；
`installed` 表示 `<install>/mods/<id>/modinfo.lua` 是否存在。`id` 升序。

```json
{
  "cluster": "Cluster_A",
  "shards": ["Caves", "Master"],
  "inconsistent": true,
  "inconsistent_shards": ["Caves"],
  "mods": [
    {
      "id": "2001",
      "name": "Options Mod",
      "enabled": true,
      "installed": true,
      "mismatch": ["Caves"],
      "options": [
        {
          "key": "amount",
          "label": "Amount",
          "default": 2,
          "type": "number",
          "options": [1, 5, 10],
          "range": {"min": 1, "max": 10}
        },
        {
          "key": "mode",
          "label": "Mode",
          "default": "easy",
          "type": "select",
          "options": ["easy", "hard"]
        },
        {
          "key": "fast",
          "label": "Fast",
          "default": false,
          "type": "boolean",
          "options": [true, false]
        },
        {
          "key": "list",
          "label": "List",
          "default": ["a"],
          "type": "multi",
          "options": ["a", "b"]
        }
      ],
      "values": {
        "amount": 5,
        "mode": "hard",
        "fast": false,
        "list": ["a"]
      }
    }
  ],
  "warnings": []
}
```

字段说明：

- `options[].type`：`number` / `string` / `boolean` / `select` / `multi`。
  - modinfo 显式写 `type` 时优先；
  - `multi = true` 或 `default` 是数组时为 `multi`；
  - 否则按 `options` 元素类型推断（全数字→`number`、全字符串→`select`、
    全 bool→`boolean`）。
- `options[].options`：配置项可选值数组；选项写成 `{description=..., value=...}`
  时取其中的 `value`。
- `options[].range`：仅 `number` 类型且存在数值范围时出现；优先使用
  modinfo 里的 `range = {min=..., max=...}` / `min`+`max`，否则取
  `options` 的最小/最大值。
- `values`：master 的当前覆盖值；缺省时回填 modinfo 的 `default`。
  未下载模组只返回 overrides 里能读到的原值。
- `enabled`：master 覆盖条目的 `enabled`，缺省 `false`。
- `installed=false` 时 `options` 为空数组，`name` 可为 `null`。
- 各 shard 的 `enabled` / `configuration_options` 与 master 不一致时
  `inconsistent=true`，并在对应条目给 `mismatch`。

### `PUT /api/saves/{cluster}/mods/{id}`

请求：

```json
{"enabled": false, "options": {"amount": 10, "mode": "easy"}}
```

`enabled` 与 `options` 至少给一个。

行为：

- 把 `enabled` 与 `configuration_options` 写入该存档**每个 shard** 的
  `modoverrides.lua` 中 `["<id>"]` 条目；各文件其他 mod、未知字段、注释、
  空行逐字节保留。
- 字段不存在时在条目表内补写；整个 mod 条目不存在时追加到 `return { ... }`
  表尾。
- 写前备份为 `modoverrides.lua.bak.<UTC>`；同目录 tmp + `rename` 原子写。
- 某个 shard 写失败时继续写其余 shard，HTTP 200 返回 `ok:false` 与
  `errors:[{shard,error}]`。

校验：

- 未知 option key → 400；
- 类型不符 → 400；
- `select` / `multi` 的值不在 `options` 中 → 400；
- `number` 超出 `range` → 400。
- 未下载模组传 `options` → 400（`enabled` 仍可写）。

响应：

```json
{
  "ok": true,
  "written": ["enabled", "options.amount", "options.mode"],
  "shards": ["Caves", "Master"],
  "restart_required": true,
  "backups": [
    "/srv/dst/DoNotStarveTogether/Cluster_A/Caves/modoverrides.lua.bak.20261212T120000Z",
    "/srv/dst/DoNotStarveTogether/Cluster_A/Master/modoverrides.lua.bak.20261212T120000Z"
  ],
  "errors": []
}
```

### `/api/mods/add`

结构不变；`enable` 缺省为 `false`。前端不再默认勾选启用，需要启用时再调用
上面的 `PUT .../mods/{id}`。
