# 23. 控制台 shard / 日志 / 命令 API（17d）

17d 在 `dstjit serve` 上补三块前端契约：shard 列表、日志读取字段、
控制台命令发送。**不新增 CLI 子命令**；命令发送与 `dstjit cmd` 共用
同一份 FIFO 发送实现（`crates/dstjit-cli/src/cmd.rs` 的
`send_line` / `is_fifo` / `wait_response`），CLI 的输出与退出码不变。

## cluster 解析规则

三个 API 统一按以下顺序解析当前 cluster：

1. `<server>/bin64/lib64/dstjit/console.json` 的 `active_cluster`；
2. 都没有时退回本进程**最近一次 start** 的 cluster；
3. 仍没有 → `400 {"error":"no active cluster"}`。

`console.json` 由 17c 的 `POST /api/saves/{cluster}/apply` 写入。

## GET `/api/console/shards`

```json
{
  "cluster": "Cluster_X",
  "shards": [
    {
      "name": "Master",
      "is_master": true,
      "channel_ready": true,
      "log_path": "<lib>/DSTJIT_Cluster_X_Master.log",
      "log_exists": true
    }
  ]
}
```

- shard 列表来自当前 cluster 的 `server.ini` 子目录（与 `run` 的发现规则一致）。
- `channel_ready`：`<lib>/console.<cluster>.<shard>` 是 FIFO 且进程可写。
- `log_path`：`<lib>/DSTJIT_<cluster>_<shard>.log`；`log_exists` 为文件是否存在。

## GET `/api/logs`

参数与 17a 相同：

- `shard`（必填）：shard 名；
- `lines`：1..10000，缺省 200。

响应在原有行数组之外补 cluster / shard / path：

```json
{
  "cluster": "Cluster_X",
  "shard": "Master",
  "path": "<lib>/DSTJIT_Cluster_X_Master.log",
  "lines": ["raw line 1", "raw line 2"]
}
```

`lines` 是原始文件行，不做服务端解析或格式化。通道已存在但日志文件
尚未生成时返回 `lines: []`（200），不报错。

## POST `/api/console/cmd`

请求：

```json
{
  "text": "c_save()",
  "shard": "master",
  "wait": false,
  "timeout_ms": 5000
}
```

- `text`：必填；空串或只有空白 → `400 {"error":"text is empty"}`。
- `shard`：缺省 `"master"`；支持 `"all"`，语义与 `dstjit cmd` /
  `cluster::select_shards` 完全一致。
- `wait`：缺省 false。true 时在发送后读取该 shard 日志的新行，
  最多等 `timeout_ms`（缺省 5000，范围 0..600000）。
- 发送内容严格为 `text + "\n"`，与 CLI 拼接 argv 后发送的一行一致。

成功响应：

```json
{
  "sent": [
    {"shard": "Master", "ok": true, "lines": []}
  ],
  "error": null
}
```

`wait=true` 时 `lines` 是该 shard 在本次发送后新增的原始日志行；
超时无输出时为空数组，仍算 `ok=true`。

错误：

| 场景 | 状态码 | 响应 |
| --- | --- | --- |
| 没有 active cluster | 400 | `{"error":"no active cluster"}` |
| text 为空/全空白 | 400 | `{"error":"text is empty"}` |
| 通道缺失（FIFO 不存在或不可写） | 409 | `{"error":"console channel not found","shard":"Master"}` |
| shard 名不合法 | 400 | 沿用 `select_shards` 的错误信息 |

`shard="all"` 时逐个 shard 发送；某个 shard 通道缺失不会阻止其他 shard
收到命令，但整体响应仍按契约返回 409 并给出第一个缺失的 shard。

## 与 `dstjit cmd` 的等价关系

serve 直接调用 CLI 的同一组函数：

- `cmd::is_fifo(channel)`：判断控制台 FIFO；
- `cmd::send_line(channel, text)`：`text + "\n"` 写入 FIFO；
- `cmd::wait_response(log, start_offset, timeout)`：轮询日志新增行。

因此 FIFO 打开方式（`O_WRONLY | O_NONBLOCK`）、等待语义、日志偏移规则
与 CLI 完全一致。CLI 侧的 stdout 文本、退出码（通道缺失=2、等待超时
strict=4）没有改动。

## 测试

`crates/dstjit-cli/tests/console_api.rs` 的
`console_shards_logs_and_cmd_contract` 覆盖：

- `channel_ready` 真/假两态与 `log_exists`；
- 无日志文件时 `/api/logs` 返回空数组；
- 单 shard 发送（测试自己打开 FIFO 读取并校验收到的 `c_save()\n`）；
- `shard="all"` 两个 shard 都收到；
- `wait=true` 回传新增日志行；
- 通道缺失返回 409 且带 `shard` 字段；
- 空 text 返回 400。
