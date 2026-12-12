# 17n + 17o：SpotlightCard / motion 进场 / 光标开关 / 存档搜索与布局

## 一、面板光效改用 React Bits SpotlightCard（17n）

- 安装：`npm run rb:add -- SpotlightCard` → `src/components/rb/SpotlightCard/SpotlightCard.tsx`
  （TS-TW，0 依赖），manifest 已登记；`rb:check` 结果为 `SpotlightCard: ok`（源码未改）。
- 集成方式：`src/components/ui/Card.tsx` 现在是 SpotlightCard 的包装：
  - 我们用 `className`/`style` 覆盖回自己的外观：`rounded-xl`（12px）、`p-0`、
    `border border-line`、背景/阴影变量置为透明/无；
  - SpotlightCard 只负责指针跟随的光效层（`light` + `edge` + 遮罩边框），
    未替换我们的透明底 + 边框 + 字号间距；
  - 配置：`spotlightColor="var(--accent)"`、`spotlightSize=260`、`softness=0.7`、
    `intensity=0.08`、`borderGlow=0.42`、`proximity=0`、`smoothing=0.3`、
    `flare=false`、`grain=0`、`ambient=false`（overlay 强度按主题 palette 缩放，
    属于 17n "与现在一致或更收敛" 范围内的取值）；
  - 手写的 `usePanelGlow` 与 `.panel-glow-*` CSS 已删除。
- 说明：SpotlightCard 的根是 `div`，因此 Card 的根节点从 `section` 变成 `div`
  （`as` prop 不再有意义，已移除）；类名、尺寸、圆角、边框、背景与子布局不变。
- MagicBento 内的图表卡/控制台继续 `glow={false}`：这些 Card 不挂 SpotlightCard，
  不产生第二层光效。
- 实测（光标停在面板中央，computed opacity）：

| theme | fill 层 | edge 层 |
| --- | --- | --- |
| light | 0.022 | 0.289 |
| dark | 0.079 | 0.415 |

  移出后淡出到 ~0.001/0.011；MagicBento 卡片没有 spotlight 层。
- 动效关闭 / `prefers-reduced-motion`：Card 直接渲染普通 `div`，
  SpotlightCard 及其光效层完全不挂载（实测 spotlight 卡数量 = 0）。
- 长列表：光效只挂在 Card 容器上；角色控制台物品网格打开后是 20 个 tile，
  spotlight 容器仍只有日志/角色 2 个，没有逐项光效。

## 二、进场动画改用 motion（17n）

- 不再使用 CSS keyframes：Card 挂载后调用 `animate(element, { opacity: 1, y: 0 },
  { duration: 0.2, delay: min(index,8)*0.03, ease: [0.22,0.61,0.36,1] })`，
  即 200ms、上移 8px、淡入、30ms 错峰（与 17m 参数一致）。
- 初始内联样式只在挂载且动效开启时给 `opacity:0; translateY(8px)`，避免闪烁；
  数据刷新不重新挂载（实测输入搜索/5s 刷新后 `getAnimations().length = 0`，
  opacity/transform 保持 1/none）。
- SpotlightCard 根节点没有对外 ref，Card 用 `useId()` + `getElementById` 定位根
  div 执行 motion 动画，未修改 registry 源码。
- 动效关闭或 reduced-motion：不写初始 opacity、不调用 animate、不挂 SpotlightCard。

## 三、SplashCursor 开关（17o）

- 顶栏主题组左侧新增 `role="switch"`（复用 `Toggle`），aria-label「光标特效」、
  title 说明，位置在主题组左侧 10px（38×22，主题组 114×30，700 宽仍单行 52px 高）。
- 状态存 `dstjit.cursorfx`（默认开）；关闭时 `CursorBackdrop` 不渲染懒加载组件。
  实测：关闭后 reload 没有任何 `SplashCursor` 请求；再打开才出现 1 次 chunk 请求。
- 全局「动效」关闭或 `prefers-reduced-motion` 时，该开关 `disabled`，
  title 为「光标特效不可用：全局「动效」已关闭，或系统开启了减少动态效果」。
- 17o 补充：SplashCursor 不透明度统一为 **0.1**（light/dark 相同，实测 computed
  opacity 都是 0.1）；反色规则不变（light `#000000` / dark `#ffffff`）。
- 按新规则不做视觉判定：0.1 的实际观感（尤其深色下白色流体是否偏淡）留给老板确认。

## 四、存档页表单重叠（17o）

- 移除右栏 ScrollStack，表单改为普通文档流 + `flex flex-col gap-3`，
  外层 `scroll-slim overflow-y-auto` 独立滚动；各卡 `position: static`、
  `transform: none`。
- 实测 1440×900：右栏 `scrollHeight/clientHeight = 2906/624`，滚动到底部时三张卡
  的 top/bottom 依次衔接（gap 12px，无重叠）；700×900：`2980/292`，同样无重叠；
  两种宽度 `document.scrollingElement.scrollHeight === clientHeight`。
- 切换存档（Cluster_Winter）后表单正常重排，卡片数 3，页面仍不滚。

## 五、存档列表即时搜索（17o）

- 列表卡顶部新增搜索框：搜索图标 + 清空按钮（X），250ms 防抖，
  cluster 名大小写不敏感子串匹配；下方显示「匹配 N / 共 M」。
- 实测输入 `ALPHA`：80ms 时仍为 3/3，480ms 后变为 1/3 且列表 1 行；
  无结果时显示「没有匹配的存档」+「清空搜索」；清空后恢复 3/3。
- 键盘：输入框 ArrowDown 聚焦第一行，行内 ArrowUp/ArrowDown 移动，
  Enter 选中（实测从 row 0 移到 row 1 后回车，右侧切到 Cluster_Beta）；
  Escape 清空搜索。
- 搜索只过滤列表，active/running 徽标语义不变；输入时列表 Card 不重新挂载，
  无进场动画重放（DOM 节点 identity 不变）。

## 六、构建

```text
dist/assets/index-CbmfpIHf.js  1,089.74 kB │ gzip: 328.30 kB
dist/assets/SplashCursor-*.js     21.28 kB │ gzip:   7.14 kB
```

- 对比 17m 的 1,086.93 kB：+2.81 kB（SpotlightCard 取代手写光效；
  同时存档页不再引用 ScrollStack，被摇掉，抵消了一部分）；
- `npm run lint`、`npm run build` 通过；全路由 `doc.scrollHeight === clientHeight`、
  无横向溢出、无 JS 报错。

## 七、React Bits 组件 vs 我们的适配

- React Bits：SpotlightCard（光效）、MagicBento（bento/内置光效）、
  SplashCursor（光标流体，懒加载）、StarBorder、RubberSegment、SquishSwitch 等。
- 我们的包装/适配：`Card`（外观覆盖 + 动效开关/reduced-motion 分流 +
  motion 进场 + bento opt-out）、`CursorFxProvider`/顶栏开关、`CursorBackdrop`
  （懒加载/降级/透明度/颜色）、存档页搜索与表单布局。
