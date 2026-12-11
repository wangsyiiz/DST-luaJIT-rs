# 17m 面板光效 / 进场动画 / 图标主题 / 控制台底部

## 一、面板光效（Card 统一挂载）

`src/components/ui/Card.tsx` 内新增 `usePanelGlow`：每个 Card 监听自己的
`pointermove / pointerenter / pointerleave`，用 rAF 把指针相对面板的坐标写进
`--panel-x / --panel-y`，hover 时把 `--panel-glow` 0→1（180ms 淡入）。

- 边框：`1px` 遮罩（`mask-composite: exclude`）的径向渐变，
  `color-mix(in srgb, var(--accent) 40%, transparent)` 到透明，半径 260px；
- 内发光：同位置的 320px 径向渐变，accent 7%，放在 `z-index:-1`（卡片 `isolate`），
  只在边框内侧轻微提亮，不盖文字；
- 强度比 MagicBento 略弱；指针事件全部 `pointer-events:none`，可读性不受影响；
- 只挂在面板（Card）上，长列表的行没有逐行光效；
- 动效关闭或 `prefers-reduced-motion` 时不渲染两个光效层（`useEffects().motionEnabled`）。

覆盖：日志、角色控制台、存档左列表/右表单/空态、模组新增+列表、定时任务表、
插件卡、Settings 三个分组。MagicBento 内的图表卡与启停控制台用回它自带的光效，
通过 `glow={false}` 避免叠加两份。

## 二、进场补间（统一到所有面板）

Card 在首次挂载时加 `.panel-enter`：

- `translateY(8px) → 0` + 淡入，200ms，`var(--ease-out)`，不缩放、不弹跳；
- 同屏按阅读顺序 30ms 错峰：`--panel-enter-delay = min(enterIndex, 8) * 30ms`；
- MagicBento 的 `intro` 关闭，图表卡（0/1）、控制台（2）、日志（3）、
  角色控制台（4）与其它页面统一用同一套动画；
- 动画开关在挂载时冻结：数据刷新不会重放（实测定时任务 5s 自动刷新前后
  `animation.startTime` 不变），路由切换重新挂载才会再跑一次；
- 动效关闭 / reduced-motion：不输出该 class，直接显示。

## 三、SplashCursor 颜色

- light → `['#000000']`，dark → `['#ffffff']`（纯黑/纯白）；
- theme 切换只更新组件 props / settingsRef，canvas 不重建（实测切换前后
  canvas 节点 id 不变），新建的流体立即使用新颜色；
- 透明度保持 light 0.3 / dark 0.22；触屏、reduced-motion、动效关闭、页面隐藏
  的降级逻辑不变。

## 四、主题互斥按钮组改图标

- 三个选项改为图标：显示器（跟随系统）/ 太阳（浅色）/ 月亮（深色），不显示文字；
- 每个按钮有真实 `aria-label`（跟随系统 / 浅色 / 深色）和 `title` tooltip；
  `RubberSegment` 的 item 增加可选 `ariaLabel`（SegmentedTabs 透传）；
- 选中态仍是原来的滑块指示 + 底色，方向键 ←/→ 切换并持久化（实测
  `dstjit.theme` = light/dark，system 时清除）；
- 每个按钮 36×24，整组 114×30；700 宽顶栏仍是 52px 单行、无换行、无横向溢出。

## 五、启停控制台底部

- 结构调整：信息区（存档/Shards/提示）在可滚动的 flex-1 区域，操作区
  （pids + 启动/停止）独立成卡片底部 footer；
- 1440×900 与 1280×800：信息区 `scrollHeight == clientHeight`（184/184），
  按钮底部距卡片底边 13px（12px padding + 1px border），不再留大块空白；
- StarBorder 仍只在运行中挂载，外壳与按钮同为 190×32，尺寸不变。

## 六、收口

`npm run build` / `npm run lint` 通过，dist 重建；懒加载 SplashCursor chunk
仍为独立文件（21.28 kB / gzip 7.14 kB）。全路由扫过
`doc.scrollHeight === clientHeight`、无横向溢出、无 JS 报错。
