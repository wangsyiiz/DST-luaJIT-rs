# 27：监控页 Tick 耗时卡片

## 数据

- `GET /api/tick?shard=<name>` 跟随日志右栏的 shard tab（`ShardSelection` 的
  `activeShard`）；`series` 画 p50 / p95 / p99 三条线，`window` 只用于卡头当前值，
  `total.n` 用于累计 tick 数（`total` 为 null 时显示 `—`）。
- 轮询 2s，与 `/api/logs`、`/api/console/shards` 同频；`/api/state.tick_probe=false`
  或响应 `enabled:false` 时降级为 30s 重试。服务未运行时停轮询并显示空态。
- `series` 为空但 `window` 有值时，X 轴按单点 `t ± 30s`，三条线各画一个点，
  卡头数值照常显示；不会伪造 0 线。

## 图表

- 绝对时间轴：`t` 为 Unix 秒，tickFormatter 沿用 `HH:mm:ss`。
- Y 轴固定档位：取 `max(series[].p99)`，按 `0.1/0.2/0.5/1/2/5/10…` 步长表选
  不小于 `max/4` 的步长，domain `[0, step*4]`，`interval={0}` 固定 5 个刻度；
  不随每个点浮动。
- 颜色沿用 `--chart-1..3`；图例 p50/p95/p99 可点击隐藏/恢复。

## 布局与空态核对

Mock（`VITE_MOCK=1`）实测：

| viewport | Tick 卡 | 卡头右侧 | 图表 SVG | 左栏滚动（client / scroll） |
| --- | --- | --- | --- | --- |
| 1440×900 | 346×152 | 199×20 | 328×80 | 692 / 772 |
| 1440×700 | 346×152 | 199×20 | 328×80 | 492 / 772 |
| 700×900 | 620×152 | 199×20 | 602×80 | 313 / 772 |

- 三档都没有横向溢出（doc scrollWidth = clientWidth）。
- 探针关闭：卡头 `p99 — / avg — / n —`，图表不渲染（0 个图例、0 条曲线），
  空态文案 `tick_probe: false`；停止服务时同一位置显示 `stopped`。
- shard 跟随：日志 tab 从 Master 切到 Caves 后，卡头由
  `p99 0.541 / avg 0.254 / n 17926` 变为 `p99 0.501 / avg 0.244 / n 8940`。
- 单点样例（`series: []`、`window` 有值）：3 个点、0 条曲线，卡头数值正常。

## Mock

- `mockTick.enabled = true`：`/api/tick` 返回 42 个窗口的固定序列；
  `mockTick.enabled = false`：返回 `{"enabled":false,"shards":[]}`。
- `/api/state` 的 `tick_probe` 与 `mockTick.enabled` 一致。
