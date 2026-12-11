# 17q：全局统一为 React Bits BorderGlow

## 一、vendor 记录

- `npm run rb:add -- BorderGlow` → `src/components/rb/BorderGlow/BorderGlow.tsx`
  （BorderGlow-TS-TW，0 依赖；registry JSON sha256
  `e7d5bdea8b97698fe34e3a0986f3c6c274b5edcd4290eb3270d3a8a0923e14bd`，
  fetchedAt 2026-12-11T18:29:24.154Z）。
- `rb:list` 能看到 BorderGlow；`rb:check` 显示
  `BorderGlow: local file modified since install`——本地只做了布局适配：
  - 新增可选 `bare`：去掉内置 `grid` 与 transform/surface shadow；
  - 新增可选 `contentClassName`（Card 传 `contents`，children 仍参与外层布局）；
  - 透传 `...rest`（`id` / `data-panel`）并在最后合并 `style`（进场动画的初始
    opacity/transform）。
  默认参数与交互逻辑（pointer 角度/边缘距离、mesh 渐变、mask）未改。

## 二、Card 与 MagicBento

- `Card` 不再使用 SpotlightCard：光效层改为 BorderGlow（`bare` 根 + `contents`
  内容容器）。保留自己的透明底、`border-line`、圆角（`borderRadius` 12 / 8）与 padding。
- 传参：`backgroundColor="transparent"`、`colors={['var(--accent)']}`；其余参数全部用
  BorderGlow 默认值（edgeSensitivity 30、fillOpacity 0.5、glowRadius 40、coneSpread 25…）。
  颜色只来自 `var(--accent)`（light 解析为 rgb(23,23,23)，dark 为 rgb(222,222,222)）。
- BorderGlow 自带的 outer box-shadow 仍用它的默认 `glowColor`（`40 80 80`），
  但面板保留 `overflow-hidden`，这一层被裁剪；实际可见的是 mesh 边框/填充层
  （颜色来自 accent）。这是组件默认值与“透明底 + 面板裁切”的组合结果，未改数值。
- 挂载条件：`glow && effects.motionEnabled`（reduced-motion 时 effects 也为 false）；
  关闭时直接渲染普通 div，不出现任何 BorderGlow 层。
- 监控页 MagicBento 只当网格：`enableSpotlight={false}`、`enableBorderGlow={false}`、
  `enableStars={false}`；ChartCard / ControlConsole 不再 `glow={false}`，与日志/角色/
  存档/模组/定时任务/Settings 一样使用 Card 的 BorderGlow。
- 为避免同页两套边框，MagicBento 的 RIM/BORDER 层在 `enableBorderGlow=false` 时
  不再渲染（源码里加了一层条件；默认 true 时行为不变）。实测 bento 卡片内
  `magic-bento__card > span.z-[4]` 数量为 0。

## 三、读数（1440×900，指针相对面板 0.25w / 0.25h）

读取的是 BorderGlow 的 mesh 边框层（`maskImage` 含 conic-gradient 的那一层）：

| 面板 | opacity | background 长度 | 背景是否完全一致 |
| --- | --- | --- | --- |
| CPU（bento 内） | 0 | 694 | yes |
| 日志 | 0 | 694 | yes |
| 存档表单（集群配置） | 0 | 694 | yes |
| 模组列表 | 0 | 694 | yes |

- 四处 `background` 字符串完全相同（同组件同参数，颜色为 `var(--accent)`）；
  root 的背景 `rgba(0,0,0,0)`、边框 `rgb(196,196,196)`（dark `rgb(82,90,125)`）、
  圆角 12px 也一致。
- **需要老板注意**：BorderGlow 默认 `edgeSensitivity=30`，边框层
  `borderOpacity = max(0, (edgeProximity*100 - (edgeSensitivity+20)) /
  (100 - (edgeSensitivity+20)))`。在 25%/25% 处 edgeProximity 恰为 0.5 →
  borderOpacity = 0，所以四处读数都是 opacity 0（字符串仍完全一致）。
  指针靠近边缘（0.05w / 0.5h）时实测 opacity 0.8（light/dark 相同）。
  没有调整任何默认数值；若希望 25% 处也可见，需要老板决定改测试点或授权调
  `edgeSensitivity` / `coneSpread`（源码变量同名）。
- `background` 相同但 `maskImage` 的 conic 角度按各面板宽高比计算，角度会不同；
  这属于指针方向，不影响本次比较的 background/opacity。

## 四、每页 data-panel 与光层

| 页面 | data-panel 数 | 有 BorderGlow 层 | MagicBento 自带 border 层 |
| --- | --- | --- | --- |
| 监控 | 7 | 7 | 0 |
| 模组 | 3 | 3 | 0 |
| 存档 | 3 | 3 | 0 |
| 定时任务 | 2 | 2 | 0 |
| 插件 | 1 | 1 | 0 |
| 设置 | 3 | 3 | 0 |

## 五、布局回归

- 监控：日志卡 692px、控制台 300px；控制台信息区 184/184 无滚动，
  footer 底部 860 / 卡片 861，StarBorder 与按钮 190×32；
- 存档：右栏 pane 正常内部滚动，tab 栏存在且不是面板；700 宽 doc 900/900 不滚；
- Settings：label 左 / control 右（1440 x=407/813），行分隔线正常；
- 进场动画仍由 motion 驱动（90ms 时 opacity≈0.13、translateY≈5px，随后到 1/0）；
- 关闭「动效」后 7 个面板、0 个 BorderGlow 层、无 opacity 0 面板。

## 六、SpotlightCard

- `grep` 结果：SpotlightCard 只在 vendored 目录与 manifest 中出现，
  `Card` 及任何页面都不再 import 它；vendored 文件保留，manifest 记录保留。

## 七、构建

`npm run build` / `npm run lint` 通过，dist 重建；主 bundle 1,091.00 kB
（gzip 328.76 kB）。全路由 doc 不滚动、无横向溢出、无 JS 报错。
