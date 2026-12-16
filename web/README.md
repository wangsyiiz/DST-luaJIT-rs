# DSTJIT Console（Web UI）

`dstjit serve` 的前端控制台。React 19 + Vite + TypeScript + TailwindCSS v4 + Recharts，
只通过相对路径 `/api/...` 访问后端；开发期由 Vite proxy 转到 `127.0.0.1:8087`。

## 技术栈

| 包 | 版本 |
| --- | --- |
| React / React DOM | 19.3.1 |
| Vite | 8.4.2 |
| TypeScript | 6.0.3 |
| react-router-dom | 7.18.7 |
| @tanstack/react-query | 5.108.7 |
| **TailwindCSS** | **4.3.5**（`@tailwindcss/vite`） |
| **Recharts** | **3.11.3** |
| motion | 12.43.0（React Bits 组件动画） |
| oxlint | 1.97.0 |

没有引入 UI 组件库（无 shadcn / antd / MUI）。图标是内联 SVG；对话框用原生
`<dialog>`；样式全部是 Tailwind 工具类 + `src/styles/theme.css` 里的设计令牌。

表单 pilot 采用 React Bits registry 源码（`src/components/rb/`）：
GlideSelect、SquishSwitch、SpringCheck、RubberSegment、SwipeToast。源码带 registry
来源注释；交互逻辑不改，`src/components/ui/` 负责 token/图标适配，图标换成本仓内联 SVG，
因此没有引入 hugeicons。

布局 pilot 的五个组件（LineSidebar / MagicBento / ScrollStack / Stepper / SwipeRow）
由 `tools/rb-add.mjs` 安装：

```sh
npm run rb:add -- <Name> --variant TS-TW [--install]
npm run rb:list
npm run rb:check      # 开发期工具，不接 lint/test-all/CI
```

`src/components/rb/manifest.json` 记录上游 JSON/文件的 sha256 与安装时间。MagicBento /
Stepper / SwipeRow 的上游 hugeicons 依赖已换成本仓图标，因此实际只依赖 motion。
Settings 的「动效」开关（`dstjit.effects`，默认开）与 `prefers-reduced-motion`
会一起关闭入场/悬浮特效；两页分栏仍各自滚动、页面本身不出现整页滚动条。

## 开发

```sh
npm ci

# 真实后端（默认代理到 127.0.0.1:8087）
npm run dev

# 换后端地址（例如本机联调用 18087）
DSTJIT_BACKEND=http://127.0.0.1:18087 npm run dev

# 纯 mock，不需要后端
VITE_MOCK=1 npm run dev
```

Mock 模式在 `src/mocks/`：

- 3 个 cluster（`Cluster_Alpha` / `Cluster_Beta` / `Cluster_Winter`），每个 2 个 shard
  （`Master` / `Caves`）；
- 600 点按 shard 的 CPU / RSS 采样（顶层总和 + shards 分项）、200 行日志、4 个 mod、完整的 cluster.ini / server.ini /
  dstjit.json schema 与可写状态；
- `/api/console/shards` 与 `/api/console/cmd`：shard tab、通道缺失 409、空命令 400、
  命令回显（`> c_save()` / Saving…）；
- 右上角 `MOCK` 徽标是**故障注入开关**：点一次让所有 `/api` 返回 500，页面进入错误态；
  再点一次恢复。状态存在 `localStorage`（`dstjit.mock.backend500`）。

`max_players=0` 会在表单就地报错并禁用保存，不发请求；后端 400 是第二道防线。

## 构建与托管

```sh
npm run build      # tsc -b && vite build，产物在 web/dist
npm run preview    # 本地预览 dist（需要自己把 /api 代理到后端）
npm run lint       # oxlint
```

前端产物默认在构建 `dstjit` 时由 `crates/dstjit-cli/build.rs` 读取 `web/dist` 并嵌入二进制
（CI 会在构建前执行 `cd web && npm ci && npm run build && npm run lint`），直接启动即可托管：

```sh
dstjit serve \
  --dir /srv/dst \
  --saves-root ~/.klei/DoNotStarveTogether \
  --bind 127.0.0.1:8087
```

本地开发时可传 `--static-dir` 覆盖内嵌前端，直接托管磁盘上的 `web/dist`：

```sh
dstjit serve \
  --dir /srv/dst \
  --saves-root ~/.klei/DoNotStarveTogether \
  --static-dir web/dist \
  --bind 127.0.0.1:8087
```

然后打开 `http://127.0.0.1:8087/`。

**为什么用 HashRouter**：`dstjit serve` 的静态托管只保证 `GET /` 返回
`index.html`，没有 SPA fallback。HashRouter（`/#/saves`）在刷新与深链接时始终回到
`index.html`，不需要后端加路由。

## 页面

| 路由 | 页面 |
| --- | --- |
| `#/` | 监控 + 启停：CPU / RSS 按 shard 的多条折线、Tick 耗时 p50/p95/p99、启停控制台（VM | status、active cluster、uptime/停止同按钮）；右栏日志（shard tabs、逐行格式化、快捷命令输入区） |
| `#/mods` | 模组：列表、新增（modid + 启用 + shard 多选）、删除（purge overrides） |
| `#/saves` | 存档：多存档列表 / active 高亮 / apply；cluster.ini 与各 shard server.ini 表单 |
| `#/plugins` | 插件占位：正在施工；将来插件从这里挂载 |
| `#/settings` | 右上角齿轮入口：dstjit.json 表单、doctor 结果、主题 |

侧边栏固定只有四项（监控 / 模组 / 存档 / 插件）；配置管理只在 Settings。
旧的 `#/control` 会重定向到 `#/`。

日志右栏按 `/api/console/shards` 分 shard tab，tab 上带运行中状态点；每行解析
时间戳 / 级别 / 来源 / 消息体后着色，解析失败降级为原文。底部命令区：

- 功能栏目前只有一个无边框图标按钮「快捷命令」，图标与条数一体、带 tooltip；点击展开列表，
  点命令只填入输入框、不直接发送。
- `shard 下拉 | input | 添加快捷命令 | 发送`。shard 默认跟随当前日志 tab；
  快捷命令存 `localStorage['dstjit.quickcmds']`；空/重复不添加。
  autocomplete 来源 = 快捷命令 + 本次会话命令 + 常见 DST 命令。
- 发送调用 `POST /api/console/cmd`；409（channel 缺失）与 400（空命令）显示后端原文。

## 目录

```text
src/
  app/              外壳、路由、query client、主题、轮询 hooks
  components/
    ui/             按钮、Badge、Card、Dialog、Field、Toast、空/错/加载态
    schema/         schema 驱动表单、键值表编辑器、写入结果、danger 确认
    icons.tsx       内联 SVG
  features/saves/   存档配置面板（schema + values + PUT + 备份结果）
  lib/api/          fetch 客户端、类型、端点
  lib/schema.ts     分组 / 校验 / 归一化
  lib/useSchemaDraft.ts  稀疏覆盖草稿（只提交改动键）
  mocks/            固定数据、路由级 mock、500 开关
  pages/            五个页面
  styles/theme.css  设计令牌（Tailwind v4 @theme）
```

## 与后端契约

按 `docs/19-console-backend.md`、`docs/20-console-saves-config.md` 与
`docs/23-console-cmd-api.md`（17a/17c/17d）实现：

- `/api/health` `/api/state`（含 `tick_probe`）`/api/metrics?window=600` `/api/tick?shard`
  `/api/logs?shard&lines`
- `/api/console/shards` `/api/console/cmd`
- `/api/server/start|stop`
- `/api/mods` `/api/mods/add` `DELETE /api/mods/{id}`
- `/api/saves`（数组）`/api/saves/active`（未应用时 404）`/api/saves/{cluster}/apply`
- `/api/saves/{cluster}/schema|values`、`/api/saves/{cluster}/{shard}/schema|values`
- `/api/config/schema` `/api/config`
- `/api/plugins`

`/api/metrics` 的每个样本是 `{t,cpu_pct,rss_kb,shards:[{name,cpu_pct,rss_kb}]}`：
顶层是总和，`shards` 是分项；图表每个 shard 一条线，缺失点断线（`connectNulls=false`），
没有 shard 时显示空态。

`GET /api/saves/active` 的 404 被当作“未应用存档”，不显示错误。

## 已知边界

- 17c 没有 doctor HTTP 端点。Settings 会在 `GET /api/config` 响应带 `doctor` 时渲染
  PASS/WARN/FAIL；真实后端不带时显示明确的“不可用”说明。Mock 会带 7 项 doctor 数据。
- 未在真实后端上执行写盘（apply 之外的 PUT），避免改动本机存档 / dstjit.json；
  写盘路径（含 danger confirm、备份路径、restart_required）由 mock 全流程验证。
