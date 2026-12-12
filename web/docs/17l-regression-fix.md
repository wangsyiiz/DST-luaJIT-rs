# 17l 回归修复：侧栏导航 + 监控页高度

## 一、侧栏导航（AppShell.tsx）

根因：`LineSidebar` 只接受 `string[]` 标签，17j 接入时只传了 `NAV.map(i => i.label)`，
图标全部丢失；同时用 `key={activeIndex}` 整组件重挂来同步路由，切页会闪。

修复：侧栏改为直接渲染 `NavLink` 列表（保留 17j 的滑动指示线外观，自绘一条
3px 的绝对定位指示条，按当前路由的条目 `offsetTop/offsetHeight` 定位，路由变化时
用 `transition-[top,height]` 滑动，动效关闭时无过渡）：

- 条目 36px 高（`h-9`）、图标 16px、图标与文字间距 10px（`gap-2.5`）、整列仍是 232px；
- 文字用常规比例字体，不再等宽堆叠；
- 选中态：`bg-hover/60` 底色 + `font-semibold` 加粗 + 左侧 3px 指示条 + `text-ink`；
- 未选中：`text-muted`，hover `bg-hover/25` + `text-ink`；
- `NavLink` 是原生 `<a>`，Tab 可达、Enter 跳转，`aria-current="page"` 由路由器维护；
  实测焦点轮廓 `outline 2px solid`；不再有 `key` 重挂。

## 二、监控页高度（MonitorPage.tsx）

根因：

- `MagicBento` 固定 `rowHeight={320}`，两张图各 `rowSpan=2` + 控制台一行
  → 左栏内容约 984px，而视口可用高度只有 692px（1440×900），只能靠左栏内部滚动；
- 右栏日志写死 `min-h-[560px]`、角色控制台 `min-h-[240px]`，1280 宽时两栏叠在
  一起需要 812px，实际只有 592px，被裁切。

修复：

- 左栏用 `ResizeObserver` 读实际可用高度 `H`，控制台固定 `CONTROL_ROW = 328px`
  （等于控制台自然高度），图表行高 `chart = max(240, H - 328 - 12)`；通过
  `gridTemplateRows: chart control` 让 MagicBento 精确填满：
  1440 时 `352 + 12 + 328 = 692`，1280 时 `252 + 12 + 328 = 592`；
- 图表卡去掉写死的 `min-h-[330px]`、内层 `min-h-[260px]`（只改高度约束，
  字号/线宽/边距未动），避免再撑破行高；
- 控制台 `Card` 改为 `h-full flex-col`，内容区 `min-h-0 flex-1 overflow-y-auto`，
  高度不足时在控制台内部滚动而不是被裁切；
- 右栏：日志 `flex-1 min-h-[240px]`，角色控制台 `h-[200px] shrink-0`（<1400 时）；
  右栏自身 `overflow-y-auto`，日志与角色内部各自滚动；
- <1200 的两行布局改为 `1fr / 1fr`。

### 实测（mock，`document.scrollingElement`）

| viewport | document sh/ch | 左栏 h / scroll | 图表行 / 控制台行 | chart svg h | 右栏 |
| --- | --- | --- | --- | --- | --- |
| 1440×900 | 900 / 900 | 692 / 692（无滚动） | 352 / 328 | 252 | 日志 692，role 独立第三栏 692 |
| 1280×800 | 800 / 800 | 592 / 592（无滚动） | 252 / 328 | 152 | 日志 380 + 角色 200 |
| 700×900 | 900 / 900 | 313 / 580（列内滚动） | 240 / 328 | 140 | 313 / 452（列内滚动，日志 240 / 角色 200） |

三档都满足 `scrollHeight === clientHeight`、无横向溢出；图表容器高度 > 0，
Recharts SVG 正常渲染（1440: 252px、1280: 152px、700: 140px）。
700 宽时 900px 高度放不下三块面板，左栏与右栏保留各自内部滚动（17h 的约定），
文档本身不滚动。

### 关于“图表变小”

图表内部字号、线宽、`margin`、坐标轴刻度都没改；高度变小是因为布局从
“固定 320×2 的撑高行”改为按视口实际高度分配，图表行由 564px 降到 352/252px。

## 三、验证

- 全路由扫一遍：监控/模组/存档/定时任务/插件/设置 `doc.scrollHeight === clientHeight`
  且无横向溢出；
- 侧栏：图标 16px、条目 36px、间距 10px；浅色/深色选中态与未选中态区分明显；
  Tab 焦点轮廓可见，Enter 跳转，指示条随路由滑动；
- `npm run build`、`npm run lint` 通过，dist 重建；无 JS 报错。
