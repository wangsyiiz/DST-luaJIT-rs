# 22 · Web 控制台前端（17b）

实现目录：`web/`（分支 `jerry/web-ui`）。只改前端，没有改 Rust、没有合 main。

## 1. 页面清单

侧边栏固定四项；配置管理只在右上角齿轮进入的 Settings。

| 路由 | 页面 | 内容 |
| --- | --- | --- |
| `#/` | 监控 | 状态卡（running / active cluster / vm / uptime / last_exit）；CPU% 与 RSS(MB) 两张 Recharts 图；最近 200 行日志（按 shard 切换、可按 2s 刷新、自动跟随） |
| `#/control` | 启停 | “将以 `<active_cluster>` 启动”；JIT / PUC 选择；启动 / 停止；未应用存档时启动禁用并给“去存档页选择”；显示 409 / 500 的后端 error 原文；运行中切换存档提示先停再启 |
| `#/mods` | 模组 | 表格：id / 名字 / 大小 / 各 shard 启用状态 / 已下载标记；新增：modid + 是否启用 + shard 多选（全部或逐个）；删除：purge overrides 勾选 + 二次确认 |
| `#/saves` | 存档 | 多存档列表（cluster / shards / 大小 / mtime / active 高亮 / running）；apply；选中后显示 cluster.ini 与各 shard server.ini 表单，按 section 分组，editable / readonly / restart / danger 有明确标记；保存后显示 written、restart_required、备份路径 |
| `#/settings` | Settings | dstjit.json 的 11 个键（schema 驱动 + relocations 键值表）；doctor PASS/WARN/FAIL；插件占位；主题切换 |

## 2. 组件树

```text
main.tsx
├─ ErrorBoundary                 渲染异常兜底（不白屏）
└─ QueryClientProvider
   └─ ThemeProvider               system / light / dark（localStorage）
      ├─ AppRouter (HashRouter)
      │  └─ AppShell
      │     ├─ Topbar             品牌 / MOCK 500 开关 / 主题 / Settings 齿轮
      │     ├─ Sidebar            监控 / 启停 / 模组 / 存档
      │     ├─ MobileNav          <901px 的横向四项导航
      │     └─ <main><Outlet/></main>
      │        ├─ MonitorPage
      │        │  ├─ StatCard ×5
      │        │  ├─ ChartCard ×2（CPU / RSS，Recharts AreaChart）
      │        │  └─ LogsCard（SegmentedTabs + 行号 + level 着色）
      │        ├─ ControlPage
      │        │  ├─ 启动 Card（SegmentedTabs JIT/PUC）
      │        │  └─ 停止 / Last Exit / 当前实例（pids）
      │        ├─ ModsPage
      │        │  ├─ 新增 Card（Field / Toggle / Checkbox）
      │        │  ├─ 模组表
      │        │  └─ 删除 Dialog（purge overrides）
      │        ├─ SavesPage
      │        │  ├─ 存档列表（SaveRow：active / running / apply / 选中）
      │        │  └─ SaveConfigPanel（cluster.ini / server.ini）
      │        │     └─ SchemaForm → Field ×N（bool / int / float / enum / string / map）
      │        └─ SettingsPage
      │           ├─ 外观 / dstjit.json（SchemaForm + KeyValueEditor）
      │           ├─ doctor 表
      │           └─ 插件占位
      └─ ToastHost                右下角提示
```

通用件：`Button` / `IconButton` / `Badge` / `StatusDot` / `Card` / `CardHeader` /
`PageHeader` / `Dialog` / `Field` / `TextInput` / `NumberInput` / `Select` / `Toggle` /
`Checkbox` / `SegmentedTabs` / `EmptyState` / `ErrorState` / `ErrorBanner` /
`SkeletonRows` / `LoadingBlock` / `WriteResultPanel` / `DangerConfirmDialog`。

## 3. Mock 用法

```sh
VITE_MOCK=1 npm run dev
```

`src/mocks/data.ts` 提供 3 个 cluster（每个 Master + Caves）、600 点
CPU/RSS、200 行日志（含 INFO/WARN/ERROR/DEBUG）、4 个 mod、完整 ini / config schema
与写盘模拟（含备份路径与 restart_required）。

`src/mocks/handler.ts` 在 `request()` 里按方法 + 路径路由，覆盖：

- state / metrics / logs / start / stop；
- saves 列表 / active 404 / apply / cluster & shard schema & values & PUT；
- config schema / values / PUT；
- mods / add / delete / plugins。

**后端 500 开关**：右上角 `MOCK` 徽标。点击后切换
`localStorage['dstjit.mock.backend500']`，所有 `/api` 由 `client.ts` 直接抛
`ApiError(500, ...)`，查询进入错误态；再点一次恢复。Mock 模式下这个开关不影响
健康检查以外的任何真实网络。

## 4. 构建与托管

```sh
cd web
npm ci
npm run build       # tsc -b && vite build
npm run lint        # oxlint
```

产物：

```text
/home/jerry/orca/workspaces/DST-luaJIT-rs/web-ui/web/dist/index.html
/home/jerry/orca/workspaces/DST-luaJIT-rs/web-ui/web/dist/assets/*.js|*.css
```

托管：

```sh
dstjit serve --dir /srv/dst \
  --saves-root ~/.klei/DoNotStarveTogether \
  --static-dir /home/jerry/orca/workspaces/DST-luaJIT-rs/web-ui/web/dist \
  --bind 127.0.0.1:8087
```

开发期 proxy：`/api` → `http://127.0.0.1:8087`（`vite.config.ts`，可用
`DSTJIT_BACKEND` 覆盖）。

路由使用 **HashRouter**：`dstjit serve` 只托管 `index.html` 与静态资源，没有 SPA
fallback；`#/saves` 这类地址刷新时仍回到 `index.html`。

## 5. 版本

| 包 | 版本 |
| --- | --- |
| TailwindCSS | **4.3.5**（v4，`@tailwindcss/vite`） |
| Recharts | **3.11.3** |
| Vite | 8.4.2 |
| React / React DOM | 19.3.1 |
| TypeScript | 6.0.3 |
| react-router-dom | 7.18.7 |
| @tanstack/react-query | 5.108.7 |
| oxlint | 1.97.0 |

没有 UI 组件库；样式全部 Tailwind 工具类 + `src/styles/theme.css` 的设计令牌
（参考 sincecloud-web 的阶梯面色、三档文字、8/12px 圆角、11–20px 字号、4–32px 间距、
1px 边框分隔、无卡片投影）。

## 6. 状态、校验与错误

- 四态互斥：loading（骨架/Spinner）、error（红色左条 + 后端原文 + 重试）、empty（网格装饰
  + 说明 + 行动入口）、content。
- `ErrorBoundary` 兜底渲染异常；所有页面在 500 开关下显示错误态而不是白屏。
- `GET /api/saves/active` 的 404 表示“未应用存档”，在 `useActiveSaveQuery` 里转成
  `null`，不算错误。
- **max_players=0**：schema 的 `range.min=1` 校验就地报错（“不能小于 1”），保存按钮
  禁用，不发 PUT；mock 后端同时也会返回 400，形成双保险。
- 只提交改动过的键（`useSchemaDraft` 稀疏覆盖）；readonly 不进入请求；danger 字段
  改动时弹二次确认，PUT body 带 `confirm: true`。
- start 的 409（如 `select a save first` / already running）原样显示后端 `error`。
- 写盘成功后显示 `written`、`restart_required`、`backup` / `backups`。

## 7. 验收记录（本机）

1. `npm ci && npm run build`：通过；`npm run lint`：0 error / 0 warning。
2. `VITE_MOCK=1 npm run dev`：起步正常；无头 Chromium 验证：
   - 监控：`#chart-cpu` / `#chart-rss` 两个容器与 SVG 都存在；状态卡、日志正常；
   - 启停：停止 → 启动（PUC）成功，运行中启动按钮禁用；
   - 存档：3 个 cluster、apply、cluster.ini 表单、`max_players=0` 就地报错且 0 个 PUT、
     danger 二次确认、保存后 `restart_required` + `.bak.` 备份路径；
   - 模组：4 → 新增 1 条 → 删除 → 4；
   - Settings：doctor PASS/WARN/FAIL、11 个键、保存后 `restart_required` + 备份；
   - 500 开关：错误态出现，关闭后自动恢复。
3. 真实后端（本机 `dstjit serve`，含 17c，`--bind 127.0.0.1:18087`）：
   - `GET /api/saves`（真机 20+ 个存档）、cluster/shard schema & values、
     `/api/config`、`/api/mods` 均能渲染；
   - `max_players=0` 就地报错且 0 个 PUT；danger 弹窗出现且取消后 0 个 PUT；
   - Settings 11 个键与 relocations 键值表渲染，编辑后保存按钮启用（未提交写盘）；
   - 无页面级 JS 异常。
4. `dstjit serve --static-dir web/dist`：`GET /` 返回 `index.html`，`assets/*.js`
   200，五个页面可渲染；不需要 SPA fallback（HashRouter）。

## 8. 已知缺口

- **doctor 端点**：17c 最终 API 没有 `GET /api/doctor`。Settings 已实现
  PASS/WARN/FAIL 渲染与不可用说明；mock 在 `GET /api/config` 响应里附带 `doctor`
  数组用于展示。真实后端目前显示“未定义 doctor 端点”。若后续加端点或把 doctor
  并入 config 响应，前端不用改页面结构。
- 真实后端上的写盘（ini / dstjit.json）只做了“阻止非法提交”的验证，没有实际 PUT，
  以避免改动本机存档与配置；写盘成功路径由 mock 全流程覆盖。
- 打包后单 chunk ≈ 785 kB（gzip 231 kB），主要来自 Recharts；17b 不要求拆包。
