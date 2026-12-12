# 17z：玩家行两列 + 固定 Y 轴 + RSS 内存条

## 一、玩家行两列

- 桌面（≥901）行结构：`flex items-center gap-2`
  - 左列 `PlayerBody`：`flex min-w-0 flex-1 items-center justify-between gap-1.5`，
    昵称 `min-w-0 flex-1 truncate`、userid `min-w-0 max-w-[45%] truncate`，
    prefab / onworld / ADMIN / shard 全部 `shrink-0 whitespace-nowrap`；
  - 右列：`flex shrink-0 gap-1.5` 放「操作 / 踢出」普通按钮。
- 窄屏（<901）保持 SwipeRow，PlayerBody 同一行。
- 角色栏宽度从 330 调整到 430（结构宽度）：≥1400 第三列
  `minmax(430px,0.45fr)`，1200–1399 右栏 `minmax(430px,0.75fr)`；
  控制台左右分栏的左列最小宽从 180 降到 120，保证 bento 变窄后 190px 启动按钮仍在面板内
  （1440 实测右边缘 614 / 面板 625）。
- 实测（每个玩家行）：

| viewport | RoleConsole 宽 | 行 clientHeight（Alice/Bob/Charlie） | 信息区行数 | 横向溢出 |
| --- | --- | --- | --- | --- |
| 1440 | 430 | 28 / 28 / 28 | 1 / 1 / 1 | 否 |
| 1280 | 430 | 28 / 28 / 28 | 1 / 1 / 1 | 否 |
| 700 | 650 | 86 / 86 / 86（SwipeRow 行高） | 1 / 1 / 1 | 否 |

  1440 下昵称宽度 Alice 30 / Bob 91 / Charlie 80，userid 55–60，均未换行。

## 二、副标题

- RSS 图副标题「每个 shard 一条线；常驻内存」整行删除（CPU 副标题已在 17x 删除）；
  两图 header 实测 `subtitle: null`。

## 三、固定 Y 轴

### CPU

- domain `[0, 100]`，ticks `[0, 25, 50, 75, 100]`（1 shard / 2 shard 相同）。

### RSS

- 上限来自 `GET /api/system` 的 `mem_total_kb`（页面挂载时请求一次：
  React Query `staleTime: Infinity`、`refetchOnWindowFocus: false`、`retry: false`；
  实测首次挂载 1 次，主题切换 / 图例点击 / metrics 5s 刷新后仍为 1 次）。
  mock `/api/system` 返回 `mem_total_kb = 16777216`（16 GiB）、`cpu_count = 8`；
  metrics 不再携带内存/核数字段。
- 换算 domain `[0, 16384]`（MB）。
- 步长规则：`step = max(512, ceil((totalMb / 8) / 512) * 512)`，即约 8 段、
  512 的整数倍；16 GiB → step 2048。
- ticks：`[0, 2048, 4096, 6144, 8192, 10240, 12288, 14336, 16384]`（9 个）。
  1 shard 与 2 shard 实测 domain/ticks 完全相同。
- 峰值不影响 domain 的验证：临时把 mock RSS 数据放大 3 倍（header 变 1731MB），
  domain/ticks 仍为 `[0..16384] / 2048 步长`，随后已还原 mock。
- `YAxis interval={0}`，确保固定 ticks 全部渲染（否则 Recharts 会自动隐藏一个）。
- `/api/system` 失败（临时 mock 404 验证）时降级：RSS domain 回到数据最大值向上取整
  512（577MB → ticks `[0, 512, 1024]`），右上角退回原来的 `577.0MB` 数值、不显示进度条；
  页面无报错。
- CPU 图例左侧显示 `实际线数 / cpu_count 核`（mock 8 核时 2 shard×2 核显示「4 / 8 核」），
  只用 `cpu_count` 做显示，不生成不存在的线；`/api/system` 失败时不显示该计数。

## 四、RSS 内存进度条

- 右上角从原来的数值改为「进度条 + `577 MB / 16.0 GB`」：
  - 进度条 64×6px（`h-1.5 w-16`，track `bg-hover/70`，fill `bg-accent`），
    与数值同一行、容器 `h-5`（Badge 高度）对齐；
  - 分母 `mem_total_kb / 1024 / 1024`（GB），分子为最新顶层 `rss_kb/1024`；
  - 实测 577MB/16GB 时 fill 宽 2px（577/16384≈3.5%）。
- 数值用 `text-xs`（与 20px 徽标高度一致）；这是本单「高度与现有徽标一致」的要求，
  其余字号/间距未改。

## 五、构建

`npm run build` / `npm run lint` 通过，dist 重建；主 bundle 1,083.78 kB
（gzip 327.41 kB）；全路由 doc 900/900 不滚、无横向溢出、无 JS 报错。
