# 17v：启停按钮对齐 + 玩家行/图标

## 一、启停按钮对齐

- 外层 footer 行不变；按钮改为固定放在 `<div className="ml-auto shrink-0">` 里，
  由这个占位统一负责右对齐。
- `StartGlow` 只做装饰：不再带 `ml-auto`，active 时用 `StarBorder` 包裹、
  inactive 时直接返回按钮；两种状态的按钮宽度都是 `min-w-[190px]`。
- 实测（getBoundingClientRect）：

| viewport | 状态 | button x | button right | StarBorder |
| --- | --- | --- | --- | --- |
| 1440×900 | 未运行 | 647.9 | 837.9 | — |
| 1440×900 | 运行中 | 647.9 | 837.9 | 190×32，x=647.9 |
| 700×900 | 未运行 | 456 | 646 | — |
| 700×900 | 运行中 | 456 | 646 | 190×32 |

  两档 x/right 差值均为 0；StarBorder 与按钮同尺寸、同 x，不参与布局。

### 同类自查

- 模组「下载/已下载」：同一个 Button 组件，只改文字与 disabled，外层
  `justify-end` 容器不变；右边缘不会跳（宽度变化只影响左边缘）。
- 存档「应用」→「已应用」：右栏 titlebar 的操作组是 `ml-auto` 容器，
  Button/Badge 切换时右边缘不动。
- 玩家「踢出」：按钮一直存在，不换组件。
- 只有 StartGlow 原来把 `ml-auto` 挂在条件包装上，已经修掉。

## 二、玩家行信息

- `PlayerBody` 改为一个 `flex flex-wrap items-center gap-1.5` 行：
  昵称（`max-w-[45%] truncate`）、userid（`max-w-[45%] truncate`）、prefab chip、
  onworld/offworld、ADMIN、shard 徽标（`ml-auto shrink-0`）；
  固定字段全部 `whitespace-nowrap`，不会把一个字段拆成两行。
- 实测：
  - 700×900：3 行玩家均 1 行显示、无横向溢出；
  - 1280×800：3 行均 1 行显示、无溢出；
  - 1440×900：RoleConsole 是第三栏，卡片内容宽只有 178px；固定字段
    （prefab 40 + 状态 39 + ADMIN 52 + shard 51 + 间距 30 = 212px）已经超过
    178px，六项物理上无法排成一行，因此行会整体折成 2 行（字段仍是完整的一项一线，
    没有拆字段）。这是本单“1440 同一行”与现有 200px 窄栏/现尺寸的冲突点；
    未改任何尺寸/字号/间距，若要 1440 也单行，需要加宽第三栏或授权缩小间距。

## 三、物品图标

- `src/features/monitor/itemIcon.ts` 新增 `ICON_FILES_READY = false`；
  `iconUrl()` 在 false 时直接返回 null，ItemTile 不渲染 `<img>`，走首字母方块。
- 实测物品弹窗：20 个 tile、0 个 `<img>`、20 个首字母方块，没有破损图标请求。
- 第二批 webp 到位后只改 `ICON_FILES_READY = true`，即恢复 `iconUrl` + `onError`
  回退逻辑。

## 四、构建

`npm run build` / `npm run lint` 通过，dist 重建；主 bundle 1,091.58 kB
（gzip 329.08 kB）。
