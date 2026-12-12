# 25. 定时任务（cron）

`dstjit serve` 内置轻量定时任务：到点把一段 Lua 写进目标 shard 的
控制台 FIFO。当前只有一种类型：`type="lua"`（游戏定时）；字段结构为以后
扩展类型预留。

## 存储

文件：`<server>/bin64/lib64/dstjit/schedules.json`（与 `dstjit.json` 同目录）。

```json
{
  "schedules": [
    {
      "id": "sch_1a2b3c4d",
      "name": "每天凌晨存档",
      "type": "lua",
      "cron": "0 4 * * *",
      "enabled": true,
      "target": {"shard": "master"},
      "script": "c_save()",
      "created_at": 1795633000,
      "updated_at": 1795633000,
      "next_run": 1795665600,
      "last_run": {
        "at": 1795665600,
        "status": "ok",
        "error": null,
        "output": ""
      }
    }
  ]
}
```

- 写入：同目录 tmp + `rename` 原子替换；写前备份
  `schedules.json.bak.<UTC>`。
- 记录整体保存；更新只改已知字段，未知字段原样保留。
- `last_run` 初始为 null。`next_run` 由后端计算；禁用时为 null。
- `id` 形如 `sch_<8 位 hex>`。

## cron 与时区

- 使用 `croner` crate，支持 5 段（`m h dom mon dow`）或 6 段
  （`s s m h dom mon dow`）表达式；不支持 7 段（年）。
- 时区为**服务器本地时区**（`chrono::Local`），不是 UTC。
- 空 cron、字段数不对、解析失败 → 400：

```json
{"error":"invalid cron","detail":"..."}
```

## 执行语义

- serve 启动时加载文件，并起 tokio 后台调度任务；增删改/启停立即唤醒
  重排（`Notify`），不需要等 tick。
- 到点后把 script 一行化（去换行，用 `; ` 连接），通过
  `cmd::send_line` 写进 `<lib>/console.<cluster>.<shard>`；**不在 serve 内
  另写 FIFO 逻辑**。
- 目标 shard：
  - `target.shard="master"` → 按 cluster 的 `is_master` 选；
  - 其他值 → 必须是 cluster 里的具体 shard 名。
- 执行结果：
  - FIFO 写入成功 → `status="ok"`。**这只代表命令已送进专服 stdin，
    不代表 Lua 已在游戏里成功执行。**
  - 通道不存在 → `status="skipped"`，`error="console channel not found"`；
  - 其他发送失败 → `status="error"`；
  - 没有在跑的实例 → `status="skipped"`，`error="no running instance"`。
- 每次触发后更新 `last_run` 与 `next_run` 并落盘；skipped/error 不影响
  后续触发。
- `POST /api/schedules/{id}/run` 立即执行一次，更新 `last_run`，但不改
  `next_run`。

## API

| 方法 | 路径 | 请求/说明 |
| --- | --- | --- |
| GET | `/api/schedules` | `{schedules:[...]}`，按 `next_run` 升序（null 在后） |
| POST | `/api/schedules` | `{name, cron, script, target:{shard}, enabled?, type?}` → 新记录 |
| PUT | `/api/schedules/{id}` | 部分字段 `name/cron/script/target/enabled`（`type` 只接受 lua） |
| DELETE | `/api/schedules/{id}` | 删除；`{ok:true}` |
| POST | `/api/schedules/{id}/run` | 立即执行；`{status, error}` |
| GET | `/api/schedules/preview?cron=...&count=3` | `{next:[unix,...]}` |

限制：

- `name` ≤ 100 字符；
- `script` ≤ 8 KB；
- `preview` 的 `count` 1..10（缺省 3）。

错误码：

| 场景 | 状态码 |
| --- | --- |
| 非法 cron / 空 cron / 字段数不是 5 或 6 | 400 `invalid cron` + `detail` |
| 非法 type | 400 |
| name/script/target/count 越界或缺失 | 400 |
| id 不存在 | 404 |

## 测试

`crates/dstjit-cli/tests/console_api.rs`：

- `schedules_crud_preview_and_persistence`：增删改查、非法 cron/type/name
  400、preview 3 个递增时间、count>10 400、重启 serve 后记录还在；
- `schedules_run_now_skipped_disabled_and_triggered`：run-now 通过真 FIFO
  校验收到的单行字节、next_run 不变、Caves 缺通道记 skipped、enabled=false
  的每秒任务 2s 内不触发、`* * * * * *` 在 ~2s 内触发并更新 next_run。
