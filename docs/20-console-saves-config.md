# 20. 控制台多存档与配置表单（17c）

本单是 17a 后端（`dstjit serve`）的扩展：**Web 独占**，不新增任何 CLI
子命令。多存档、存档 ini 表单、`dstjit.json` 表单都只通过 HTTP API 暴露；
`dstjit --help` 与各子命令 `--help` 里不会出现 `saves` / `存档` / 表单类命令。

`dstjit serve` 新增一个选项：

```sh
dstjit serve --dir /srv/dst \
  [--saves-root ~/.klei/DoNotStarveTogether] \
  [--bind 127.0.0.1:8087] [--static-dir ./dist] [--history 600]
```

`--saves-root` 指向存档根目录（缺省 `$HOME/.klei/DoNotStarveTogether`），
其中每个 `Cluster_*` 目录是一个存档。应用状态写到
`<server>/bin64/lib64/dstjit/console.json`：

```json
{"active_cluster": "Cluster_A"}
```

`console.json` 由 serve 原子写；重启 serve 后仍然保持。

## A. 多存档

### 发现规则

- 只扫描 `--saves-root` 下以 `Cluster_` 开头的目录，忽略其他文件/目录。
- 存档里的 shard = 含 `server.ini` 的子目录；`is_master` 读
  `server.ini` 的 `[SHARD] is_master`。
- 名称必须是单层普通目录名（拒绝 `..` 与路径分隔符）。

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/saves` | 数组：`[{cluster, shards:[{name,is_master}], active, size_mb, mtime, running}]` |
| GET | `/api/saves/active` | `{cluster}`；没有应用任何存档时 404 |
| POST | `/api/saves/{cluster}/apply` | `{active_cluster, restart_required}`；写入 console.json |
| DELETE | `/api/saves/{cluster}` | 删除存档目录；运行中 409；删除 active 时清空 active |

`size_mb` 为目录字节数 / 1048576（保留两位小数）；`mtime` 为目录
修改时间的 Unix 秒；`running` 表示当前受控实例正在跑这个存档。

### 启动语义

- `POST /api/server/start` **不带 `cluster`** 时一律使用 `active_cluster`。
- 没有应用任何存档时返回 `409 {"error":"select a save first"}`，并且
  不会拉起任何进程。
- 带 `cluster` 时：若该名字是 `--saves-root` 下存在的 `Cluster_*`，
  直接用该存档；否则保留 17a 的旧行为（在 `<server>/DoNotStarveTogether`
  下解析）。
- 子进程命令行中的 `-conf_dir` 是该存档目录，`-cluster` 是存档名。
  其余 wrapper / `-shard` / `DSTJIT_LUA_VM` 语义与 `dstjit run` 一致。
- 运行中 apply 另一个存档：返回 200，`restart_required=true`，并带
  `message: "restart to take effect（先 stop 再 start）"`；不会自动重启。
  `stop` 后再 `start` 才使用新存档。
- 运行中 apply 当前正在跑的存档：`restart_required=false`。

## B. 存档配置表单

### API

| 方法 | 路径 | 文件 | 说明 |
| --- | --- | --- | --- |
| GET | `/api/saves/{cluster}/schema` | `cluster.ini` | 集群级字段元数据 |
| GET | `/api/saves/{cluster}/values` | `cluster.ini` | 当前值（缺失取 default） |
| PUT | `/api/saves/{cluster}/values` | `cluster.ini` | `{values, confirm?}` |
| GET | `/api/saves/{cluster}/{shard}/schema` | `server.ini` | shard 级字段元数据 + mod enabled |
| GET | `/api/saves/{cluster}/{shard}/values` | `server.ini` | 当前值 + mod enabled |
| PUT | `/api/saves/{cluster}/{shard}/values` | `server.ini` / `modoverrides.lua` | `{values, confirm?}` |

字段元数据形状：

```json
{
  "key": "max_players",
  "section": "GAMEPLAY",
  "type": "int",
  "default": 6,
  "range": {"min": 1, "max": 64},
  "label": "最大玩家数",
  "help": "...",
  "edit": "editable",
  "restart": true,
  "danger": false
}
```

`type` 为 `bool|int|enum|string|float`；枚举字段用 `options` 代替
`range`；`edit` 为 `editable|readonly`；`danger=true` 的键必须带
`confirm=true`。

### 覆盖范围

`cluster.ini`：

- `[GAMEPLAY]`：`max_players`（1–64）、`game_mode`、`pvp`、
  `pause_when_empty`、`vote_kick_enabled`、`autosave_interval`（60–3600）。
- `[NETWORK]`：`cluster_name`、`cluster_description`、
  `cluster_password`（danger）、`cluster_intention`、`cluster_language`、
  `tick_rate`（15–60）、`offline_cluster`、`lan_only_cluster`、
  `max_snapshots`（1–50）、`console_enabled`。
- `[SHARD]`：`shard_enabled`、`master_ip`、`master_port`、`cluster_key`
  （均只读）。
- `[STEAM]`：`steam_group_only`、`steam_group_id`、`steam_group_admins`。

`server.ini`：

- `[SHARD]`：`is_master`、`name`、`id`、`shard_enabled`（只读）、
  `bind_ip`（可写）、`master_ip`、`master_port`、`cluster_key`（只读）。
- `[ACCOUNT]`：`encode_user_path`。
- `[STEAM]`：`authentication_port`、`master_server_port`（只读）。

`modoverrides.lua`：每个已存在的 mod 暴露
`mod:<id>:enabled`（bool），**只改 enabled**，不碰
`configuration_options` 与其他字段。

### 写盘规则

1. **逐键校验**，全部通过后才写盘：
   - 未知键、错误类型、`edit=readonly` → 400；
   - int/float 越界 → 400；
   - enum 不在 options → 400；
   - `danger=true` 且没有 `confirm=true` → 400。
2. **只改被提交键所在行的值部分**：注释、未知键、其他行与文件其余字节
   原样保留（CRLF 也保留）。缺失的键会追加到对应 section 末尾。
3. 写前备份为 `<file>.bak.<UTC>`（同一秒多次写会追加序号）。
4. 先写同目录 tmp，`fsync` 后 `rename` 原子替换。
5. 返回：

```json
{"written": ["max_players"], "restart_required": true, "backup": "/path/cluster.ini.bak.20261211T...Z", "backups": ["..."]}
```

`written` 是实际提交的键；`restart_required` 为任一提交字段的
`restart=true`；`backup` 是第一个备份文件（没有旧文件时为 null）。

## C. `dstjit.json` 配置表单

文件位置：`<server>/bin64/lib64/dstjit/dstjit.json`（与 `run`/install 一致）。

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/config/schema` | 字段元数据（与 B 同形状） |
| GET | `/api/config` | `{path, exists, values}` |
| PUT | `/api/config` | `{values}` → `{written, restart_required, backup, backups}` |

覆盖键：

- `steamcmd`、`server_dir`、`saves_root`、`signatures`、`sentinel_dir`
  （路径类）；
- `lua_vm_type`（`jit|puc`，兼容 `game`）；
- `disable_jit_when_server`、`disable_game_scripts_zip`（bool）；
- `fail_safe`（`run_game_and_log_error`）；
- `log_level`（`error|warn|info|debug|trace`）；
- `relocations`（string → string 键值表）。

路径类字段做存在性校验：不存在或为空 → 400，错误信息包含具体键名。
写入时保留 JSON 中未知的键；写前备份、tmp+rename 原子写，规则同 B。

## Web 独占说明

- 这些能力没有对应 CLI 子命令；`dstjit --help` 与各子命令 `--help`
  不含 `saves` / `存档` / 表单命令（测试 `cli_help_has_no_saves_or_config_commands`
  已钉住）。
- `dstjit serve --help` 会出现 `--saves-root` 选项，这是 serve 的启动参数，
  不是新的 CLI 子命令。
- 不引入数据库；所有状态都是文件（`console.json`、`*.ini`、
  `modoverrides.lua`、`dstjit.json`）。

## 测试

`crates/dstjit-cli/tests/console_api.rs` 新增：

- 3 个假 cluster：列表、apply、重启 serve 保持、未 apply 时 start 409 且
  无进程、A/B 切换与命令行路径断言；
- ini 保真：注释/未知键逐字节保留、只读/越界/danger 负例、备份存在；
- mod enabled 只改 `enabled`；
- `dstjit.json` schema/get/put、未知键保留、路径不存在 400；
- CLI help 不含 saves/config 表单命令。
