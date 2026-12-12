# 17k 定时任务页 + StarBorder / SplashCursor

## 定时任务页（cron）

- 导航顺序：监控 / 模组 / 存档 / **定时任务** / 插件（`src/app/AppShell.tsx` 的 `NAV`，
  图标 `ClockIcon`；路由 `#/schedules`）。
- 列表列：名称（下方 `describeCron()` 人话，如「每天 04:00」）/ cron / 下次执行
  （相对 + 绝对）/ 目标 shard / 上次结果（ok|skipped|error + 时间，error 悬停原文，
  skipped 有「控制台通道未就绪」说明）/ 启停开关 / 操作（编辑、立即执行、删除）。
- 顶部：新建、刷新、5s 自动刷新开关；空态说明「到点通过控制台把 Lua 送进指定 shard」。
- Dialog：名称（≤100）、类型只读「游戏定时 · 执行 Lua」、cron 等宽输入、目标 shard、
  Lua textarea（≤8KB，显示行数/字节数）、启用开关；cron 防抖 300ms 调
  `GET /api/schedules/preview?cron=&count=3`，解析失败展示后端 `detail` 并禁用保存；
  400 原样显示。所有 Dialog 只能按按钮关闭（遮罩/Esc 不关）。
- 页头常驻说明：ok 只代表脚本已送进控制台 FIFO，不代表执行成功。

实现文件：`src/pages/SchedulesPage.tsx`、`src/lib/cron.ts`、`src/lib/useDebouncedValue.ts`、
`src/components/ui/Field.tsx`（Textarea）、新增 `Schedule*` 类型与 6 个 API 端点。

## mock 与真实后端验证

mock（`VITE_MOCK=1`，4 条样例：ok / skipped / disabled+error / 无 last_run）：

- 列表 4 行、人话 cron、skipped 说明、已禁用、自动刷新默认开、ok 说明条；
- 新建 / 编辑 / 启停 / 立即执行 / 删除确认全流程；
- Esc 与遮罩不关闭 Dialog，只有「取消 / 关闭 / 确认」可关；
- 1440 与 700 宽度：700 下表格换卡片，无横向溢出。

真实后端（`dstjit serve`，隔离目录 `/tmp/dstjit-17k/server` + 复制到
`/tmp/dstjit-17k/saves` 的 Cluster_1，18087 端口）：

- `GET /api/schedules` → `{"schedules":[]}`；
- `GET /api/schedules/preview?cron=0 4 * * *&count=3` → 3 个递增时间；
  `cron=nope` → 400 `{"detail":"expected 5 or 6 fields, got 1","error":"invalid cron"}`；
- UI 内新建「UI 冒烟任务」→ 列表出现、cron 预览「接下来三次」；立即执行 →
  `skipped · no running instance` toast；删除确认后列表归零；
- `POST/PUT/DELETE` 均写隔离目录的 `schedules.json`（未触碰 `~/.klei`）。
- 说明：无 active cluster 时 `/api/saves/active` 404、`/api/console/shards` 400 是后端
  既有语义，页面按空态处理。

## StarBorder（启动/停止按钮）

- 从 `https://reactbits.dev/r/StarBorder-TS-TW.json` 安装（0 依赖），源文件
  `src/components/rb/StarBorder/StarBorder.tsx`，manifest 已登记。
- 触发条件：`running && effects.motionEnabled`（`ControlConsole` 内 `StartGlow` 包装）；
  未运行、动效开关关闭、`prefers-reduced-motion` 时完全不渲染。
- 包装层零布局：`as="div"`、padding/margin 归零、`thickness=1`、`radius=8`，
  实测 shell 与按钮同为 190×32，开/关动效时按钮 x/y/宽高完全一致（190×32，位置不变）。
- 颜色取自 token：光点 `--success`，拖尾 `--accent`；`backgroundColor/borderColor`
  透明，不引入默认青紫渐变。对比度（对 bg/panel）：

| theme | --success | bg | panel | --accent | bg | panel |
| --- | --- | --- | --- | --- | --- | --- |
| light | #1a7f37 | 4.74 | 4.95 | #171717 | 16.73 | 17.47 |
| dark | #3fb950 | 5.37 | 4.90 | #dedede | 10.14 | 9.26 |

## SplashCursor（全局鼠标流体）

- 从 `https://reactbits.dev/r/SplashCursor-TS-TW.json` 安装（0 依赖，单文件），
  `React.lazy` 挂在 `CursorBackdrop`（`src/components/ui/CursorBackdrop.tsx`），Suspense
  fallback 为空。
- 层级：`fixed inset-0`、`z-index: 0`；顶栏/侧栏/移动导航/`main` 为 `z-10`，
  因此流体在画布底色之上、所有可交互内容之下；根节点 `pointer-events: none`。
- 透明度：light 0.3、dark 0.22（实测 computed opacity）。颜色取
  `--accent/--info/--success`，`rainbow=false`，quality `medium` 降低模拟分辨率。
- 降级：动效开关关闭、`prefers-reduced-motion`、非 `(pointer: fine)`、页面隐藏
  （`visibilitychange` → 卸载组件）时不渲染；组件内 DPR 上限 2，卸载时删除
  program/FBO/纹理并 `WEBGL_lose_context`。
- 懒加载 chunk：`dist/assets/SplashCursor-CUEz3p4t.js 21.28 kB │ gzip 7.14 kB`，
  主 bundle 不变（`index-DjJk7AsK.js 1,087.68 kB`）。
- 实测：1440/700 均无整页滚动条（scrollWidth = innerWidth），流体存在时导航点击正常；
  reduced-motion 上下文下 SplashCursor 与 StarBorder 均未挂载；页面无 JS 报错。

## 收口

```text
dist/index.html                           0.67 kB │ gzip:   0.38 kB
dist/assets/index-DEqi0RJY.css           85.00 kB │ gzip:  16.60 kB
dist/assets/SplashCursor-CUEz3p4t.js     21.28 kB │ gzip:   7.14 kB
dist/assets/index-DjJk7AsK.js         1,087.68 kB │ gzip: 328.96 kB
✓ built in 543ms
```

`npm run lint` 退出码 0。`.oxlintrc.json` 增加 `ignorePatterns: ["src/components/rb/**"]`：
vendor 源里的局部 `use()` 着色器 helper 会被 react-hooks 规则误判，第三方源码不参与
本仓库 lint。
