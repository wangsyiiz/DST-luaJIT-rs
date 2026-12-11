# 17p：面板原语覆盖 / 存档 tabs / Settings 行布局

## 一、面板原语覆盖

面板原语仍是 `src/components/ui/Card.tsx`（内部 React Bits SpotlightCard）。
17p 给 Card 根节点加了 `data-panel="1"`，并补了两个**只用于保持原样**的 props：

- `padded`：需要内边距的面板跳过默认的 `!p-0`，由调用方给 `!px-* / !py-*`；
- `radius`：需要非 12px 圆角的面板保持原值（例如原 `rounded-lg` 的 8px）。

新增/转换的裸 div → Card：

| 文件 | 原区块 | 原 padding / 圆角 | 现值（实测） |
| --- | --- | --- | --- |
| `src/pages/SavesPage.tsx` 表单卡 | cluster.ini / server.ini 每一块 | 12px / 12px | Card 12px |
| `src/features/control/ControlConsole.tsx` | 存档启动行 | 10px 12px / 8px | 实测 10/12，8px |
| `src/features/control/ControlConsole.tsx` | Shards 多选行 | 8px 12px / 8px | 实测 8/12，8px |
| `src/pages/SchedulesPage.tsx` | 页面「ok」说明块 | 10px 14px / 8px | 实测 10/14，8px |
| `src/pages/SchedulesPage.tsx` | 新建/编辑弹窗 cron 预览块 | 8px 12px / 8px | 实测 8/12，8px |
| `src/pages/ModsPage.tsx` | 删除弹窗模组摘要块 | 8px 12px / 8px | 实测 8/12，8px |
| `src/components/schema/SchemaForm.tsx` | `WriteResultPanel` | 10px 12px / 8px | 实测 10/12，8px |

Spotlight 参数未改：`spotlightSize=260 / intensity=0.08 / borderGlow=0.42 /
softness=0.7 / proximity=0 / smoothing=0.3 / flare=false / grain=0`。

### 面板审计（每页枚举）

| 页面 | 面板（data-panel） | 光效 |
| --- | --- | --- |
| 监控 | CPU、RSS、启停控制台 | MagicBento 自带（SpotlightCard opt-out） |
| 监控 | 存档启动行、Shards 行、日志、角色控制台 | SpotlightCard ✔ |
| 模组 | 新增模组、模组列表 | SpotlightCard ✔ |
| 模组 | 删除确认弹窗里的模组摘要 | SpotlightCard ✔（弹窗关闭时 0×0） |
| 存档 | 存档列表、右栏外层面板、当前 tab 的表单面板 | SpotlightCard ✔ |
| 定时任务 | 「ok」说明块、定时任务列表 | SpotlightCard ✔ |
| 插件 | 插件面板 | SpotlightCard ✔ |
| 设置 | 外观、dstjit.json、doctor | SpotlightCard ✔ |

### 明确判定为「不是面板」的带边框块

- 徽标 / chip：`running`、`active: …`、`正在施工`、`无改动`、只读/危险标记、日志级别徽标、`code` shard chip；
- 输入类：TextInput / NumberInput / Select / GlideSelect 触发框、Checkbox、Toggle；
- 控件：RubberSegment 主题/主题 tab/日志 tab 轨道、IconButton、Button；
- CommandBar 的浮层（`bg-surface` 下拉面板）；
- 表格单元格、存档行、模组行、玩家行、物品网格 tile（`.rb-item-tile`）；
- 警告/错误提示条（warn/error 色 + 左侧竖条，语义是 alert，不是面板）；
- SchemaForm 的逐字段 `<li>` 行（表单行，不是面板）；
- Dialog 外壳本身（模态，不是页面面板）；
- AppShell 的 topbar / sidebar / main / mobile nav（布局外壳，不是内容面板；本轮未挂，等老板确认是否也要）。

## 二、SplashCursor 关闭点击喷溅

- 组件 prop：`clickSplash`（`src/components/rb/SplashCursor/SplashCursor.tsx` 第 24 行定义，
  `onPointerDown` 里 `if (!settingsRef.current.clickSplash) return;`）。
- `src/components/ui/CursorBackdrop.tsx` 传 `clickSplash={false}`。
- 实测：鼠标移动时使用 9 个 WebGL program；点击后没有新增 program（0 个），
  即没有触发 burst/crown 喷溅，同时移动的水流仍保留。

## 三、存档页 tabs + titlebar

- 结构：titlebar 一行 → tab 栏一行（RubberSegment，不是面板、无 data-panel）→ 当前 tab
  的表单面板（Card，带 data-panel + 光效）→ 表单区自己滚动。
- tab：`集群配置 (cluster.ini)` + 每个 shard 一个（`Master server.ini` …）；
  默认集群配置；切 shard 只显示对应表单；切换存档后 derive 回集群配置（无 effect setState）。
- titlebar：存档名 / active / running / shards·大小·时间 / 应用·刷新 全部 `items-center`
  单行；1440 下所有元素中心线一致（cy=208），700 下仍一行（cy=540）不重叠；doc 900/900 不滚。

## 四、光标开关移到 Settings

- 顶栏不再有 switch（`header [role="switch"]` 数量 0），主题组仍在原位置（右侧 21px）。
- Settings → 外观：两行「界面动效」「光标特效」，label 左 / 控件右，行间 1px 分隔线（实测
  border-bottom 1px，`rgb(196,196,196)`）。
- 光标特效：`localStorage dstjit.cursorfx`（默认开）；关闭后 reload 实测 0 次
  SplashCursor chunk 请求，打开后 1 次。
- 全局「动效」关闭或 reduced-motion：光标开关 `disabled`，help 显示不可用原因。

## 五、Settings 字段行布局

- `SchemaForm`：每个字段一行，左 45% 为设置名（label + key，help 在下方小字），
  右侧控件区右对齐（开关靠右、输入/下拉占满右列），行间 `divide-y divide-line`；
  三个步骤（基础/路径/高级）同一套布局；不再有每块一个小卡片。
- 实测（1440）：label x=407，control x=813（输入/下拉）或 1215（开关），同一行；
  help x 与 label 相同、位于其下方。700 宽仍 name-left/control-right（label x=40，control x=335）。
- doctor 的每行本来就是信息行，保留。

## 六、「上游」字样

- 前端唯一命中：`src/mocks/data.ts:480` `disable_jit_when_server` 的 help，已改为
  「专服模式下不使用 JIT」；UI 全文实测不再包含「上游」。
- 需要后端同步的字段（如果部署二进制早于源码）：

| key | 现文案（旧） | 建议文案 |
| --- | --- | --- |
| `disable_jit_when_server` | 按上游语义在专服模式下关闭 JIT | 专服模式下不使用 JIT |

  `web/crates/dstjit-cli/src/serve/config_api.rs:71` 已经是「专服模式下不使用 JIT」，
  若线上仍显示旧文案，需要后端重编/同步该字段。

## 七、移除选存档 Dialog 描述

- `ControlConsole.tsx` 的「选择存档」Dialog 已删除
  `description="apply 写入 console.json；运行中切换会提示先停再启。"`；实测弹窗内不再出现该句。

## 八、本轮新增/修改的解释性文案（待老板裁定，未自行删除）

| 文件:行 | 文案 |
| --- | --- |
| `src/pages/SettingsPage.tsx:111` | 卡片副标题：「主题在右上角切换；动效与光标特效即时生效」（原为「…动效开关即时生效」） |
| `src/pages/SettingsPage.tsx:115` | help：「关闭后面板光效、进场动画与其它悬浮特效退回静态；系统 reduced-motion 同样生效。」 |
| `src/pages/SettingsPage.tsx:123` | help：「SplashCursor 光标流体；关闭后不会加载它的懒加载 chunk。」 |
| `src/pages/SettingsPage.tsx:124` | help：「不可用：全局「动效」已关闭，或系统开启了减少动态效果。」 |
| `src/pages/SavesPage.tsx:177` | 搜索框 placeholder：「搜索 cluster…」（17o 加的输入提示） |
| `src/pages/SavesPage.tsx:223` | 空态 description：「没有 cluster 名包含 “…”。」（17o 加的空态说明） |
| `src/mocks/data.ts:480` | 字段 help：由「按上游语义在专服模式下关闭 JIT」改为「专服模式下不使用 JIT」 |

（aria-label / title / 错误码到人话的映射按规则保留。）

## 九、构建

`npm run build` / `npm run lint` 通过，dist 重建；主 bundle 约 1.09 MB（gzip ~329 kB），
全路由 `doc.scrollHeight === clientHeight`、无横向溢出、无 JS 报错。
