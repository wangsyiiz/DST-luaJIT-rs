# 17w：connect 信息 + 控制台左右拆分 + 按核心 CPU 图

## 一、GET /api/connect 与启停控制台拆分

- 新增 `ConnectResponse` 类型与 `api.connect()`；mock `GET /api/connect`：
  运行中且存在 active cluster 时返回
  `{cluster, world_name:"DSTJIT World", ip:"127.0.0.1", port:10999,
  command:'c_connect("127.0.0.1", 10999)', max_players:8, shard:"Master"}`，
  否则 404（handler 返回 `no active instance`）。
- 控制台拆成左右两块（`ControlConsole` 根为 grid）：
  - 左：当前存档信息（世界名 / 连接命令 + 复制 / 最大玩家数）；
  - 右：原有 shard 多选、pids、启动/停止（StarBorder）、last_exit 等，行为不变；
  - 1440 实测：信息卡 180×300、操作卡 254×300，同一行等高；启动按钮 190×32，
    右边缘 712 在操作卡右边缘 725 之内；
  - <1200（1100 实测）：上下堆叠，信息卡 160 高、操作卡 280 高，控制台区域内部滚动
    （root scrollHeight 452 / clientHeight 300），页面本身 900/900 不滚。
- 显示条件：`connect.isSuccess && data`；无 applied 存档（query disabled）或接口 404
  （停止后 refetch 报错）时整块隐藏，操作卡自动占满宽度（实测停止后 info 消失、
  ops 宽度 446；重新启动后 info 出现、180 宽）。不显示占位假数据。
- 复制：`navigator.clipboard.writeText(command)`；成功后按钮 aria-label/title 变为
  「已复制」并显示 Check 图标，2 秒后恢复 Copy 图标（实测 300ms 时已复制、
  2.3s 后恢复）；失败 `toast.error('复制失败')`（已用 reject 的 clipboard stub 验证）。

## 二、性能图表

### X 轴

- 用样本 `t`（unix 秒）作为 `dataKey`，`type="number"`，domain 为
  `[minT, maxT]`（单点时 ±30s）；tickFormatter 输出本地 `HH:mm:ss`。
- 刻度步长按跨度自适应：span ≤ 300s → 60s；≤ 900s → 300s；否则 600s；
  tick 从 ceil(min/step)*step 开始到 max。空样本 → 空态（停止后实测图例 0 条、
  显示「暂无 shard 采样…」）。
- Tooltip 的 labelFormatter 同样格式化为 `HH:mm:ss`（实测 `04:21:07`）。

### RSS

- 一条线一个 shard；shard 顺序固定表 `['Master','Caves']`，其余按名字排序追加；
  颜色 = 该顺序表下标取 `--chart-1..6`（Master=chart-1、Caves=chart-2，实测稳定）。

### CPU（按核心）

- 数据来自 `shards[].cores = [{core, cpu_pct}]`；缺 cores 的旧样本回退到 shard 总
  `cpu_pct`（单条线）。
- 每条线一个核心；多 shard 时 key/图例为 `<shard>:c<core>`，单 shard 时为 `c<core>`；
  实测默认 2 shard × 2 核 → `Master:c0, Master:c1, Caves:c0, Caves:c1`；
  只启动 Master 时 → `c0, c1, c2, c3`（1 shard × 4 核）。
- 颜色按核心号取固定色板（与 shard 共用 `--chart-1..6`）：`c0` 在 Master/Caves
  都是 chart-1，`c1` 都是 chart-2。
- y 轴保持单核百分比：`[0, 'dataMax + 20']`；RSS 仍 MB。
- 图例改为自绘：`max-height:40px; overflow-y:auto`，每条可点击隐藏/恢复
  （隐藏项 opacity 0.4），实测 4 条线点击后剩 3 条；`isAnimationActive={false}`，
  无逐点动画。
- CPU 副标题从「每个 shard 一条线」改为「每个核心一条线；相对单核，100% = 一个核跑满」
  （与实现一致；其余字号/间距未动）。

### mock

- `metrics()` 每个 shard 增加 `cores`：单 shard 时 4 核、双 shard 时各 2 核；
  核心值由 shard 总值按份数 + 正弦扰动拆分，用于两种样例。
- `connectInfo()` 提供 /api/connect 数据；停止后 404。

## 三、第三栏宽度

- 监控页 ≥1400 的第三栏从 `minmax(200px,0.42fr)` 调整为
  `minmax(330px,0.5fr)`（结构宽度，未改字号/间距）。
- 实测 RoleConsole 卡片宽 330（1440）、341（1280）、650（700）；
  3 个玩家行在 1440/1280/700 都是 1 行、无横向溢出（含 ADMIN 行）。

## 四、本轮新增文案（供老板裁定）

| 文件 | 文案 |
| --- | --- |
| ControlConsole 信息卡标题 | 当前存档 |
| ControlConsole 字段 label | 世界名 / 连接命令 / 最大玩家数 |
| 复制按钮 aria-label/title | 复制连接命令 / 已复制 |
| 复制失败 toast | 复制失败 |
| MonitorPage CPU 副标题 | 每个核心一条线；相对单核，100% = 一个核跑满 |

## 五、构建

`npm run build` / `npm run lint` 通过，dist 重建；主 bundle 1,082.89 kB
（gzip 327.17 kB）；全路由 doc 不滚动、无横向溢出、无 JS 报错。
