# 17j layout pilot

## Installer

`web/tools/rb-add.mjs` is a zero-npm-dependency Node script. Registry fetches go
through the system `curl` because Node `fetch` does not honor this workspace's
proxy. Scripts:

```sh
npm run rb:add -- <Name> [--variant TS-TW] [--install]
npm run rb:list
npm run rb:check
```

Actual install run:

```text
LineSidebar  -> write LineSidebar/LineSidebar.tsx; deps: all present
MagicBento   -> write MagicBento/MagicBento.tsx; missing: @hugeicons/react, @hugeicons/core-free-icons
ScrollStack  -> write ScrollStack/ScrollStack.tsx; deps: all present
Stepper      -> write Stepper/Stepper.tsx; missing: @hugeicons/react, @hugeicons/core-free-icons
SwipeRow     -> write SwipeRow/SwipeRow.tsx; missing: motion (already installed), @hugeicons/*
manifest     -> src/components/rb/manifest.json
```

The hugeicons imports were replaced with local SVG icons in the vendored files;
no hugeicons package was installed. `rb:list` shows upstream dependencies, so it
still displays them for provenance.

Manifest entries (upstream JSON sha256 + file sha256 + fetchedAt + deps) exist for
all five. `rb:check` reports:

```text
LineSidebar: local file modified since install
MagicBento: local file modified since install
ScrollStack: ok
Stepper: local file modified since install
SwipeRow: local file modified since install
```

These local modifications are the intentional icon/accessibility adaptations;
no upstream hash changed. `rb:check` is not wired into lint/test-all/CI.

## Components

| Component | Variant | Integration |
| --- | --- | --- |
| LineSidebar | `LineSidebar-TS-TW` | `AppShell` desktop sidebar; four nav labels, sliding marker, keyboard Enter/Space, bottom settings + v0.1.0 |
| MagicBento | `MagicBento-TS-TW` | Monitor left column: CPU/RSS charts in 2 large cells, ControlConsole in the third; only 3 effect cells |
| ScrollStack | `ScrollStack-TS-TW` | Saves right pane: cluster.ini + each shard server.ini as stacked cards; left save list remains ordinary scroll |
| Stepper | `Stepper-TS-TW` | Settings 3 steps: 基础 / 路径 / 高级(relocations); final save shows written + restart_required |
| SwipeRow | `SwipeRow-TS-TW` | Narrow player rows (操作/踢出) and mod rows (下载/删除); desktop keeps the original buttons/table |

Wrappers/tokens live in `src/components/ui/*`, `src/pages/*` and `src/index.css`.
Vendor files keep the registry provenance header and interaction logic; only
icons/tokens/accessibility labels are adapted.

## Effects

- Settings > 外观 has one “动效” switch, default on, persisted as `dstjit.effects`.
- `EffectsProvider` combines it with `prefers-reduced-motion`.
- Off: MagicBento `data-motion` removed (spotlight/stars/intro off), LineSidebar
  proximity/marker motion static, ScrollStack replaced by a plain internal-scroll
  stack, Stepper transition `none`.
- SwipeRow drag remains functional (gesture, not an entrance effect).
- MagicBento uses only 3 cells; item tiles use `content-visibility: auto`; logs
  and 3460-item grids have no per-item entrance animation.

## Design-language evidence

Panels remain transparent with 1px borders; fonts, sizes, spacing, radii and
light/dark token values are unchanged. Only the light contrast values and the
semantic text solids were tightened.

### Token contrast (light)

Against `bg #f7f7f7` / `panel #fcfcfc` / `raised #fbfbfb`:

| token | value | bg | panel | raised |
| --- | --- | --- | --- | --- |
| ink | `#060606` | 18.91 | 19.75 | 19.58 |
| muted | `#4a4a4a` | 8.27 | 8.64 | 8.56 |
| faint | `#6e6e6e` | 4.76 | 4.97 | 4.93 |
| accent | `#171717` | 16.73 | 17.47 | 17.32 |
| danger | `#c0242c` | 5.55 | 5.80 | 5.75 |
| danger-text | `#b01f27` | 6.38 | 6.66 | 6.61 |
| success | `#1a7f37` | 4.74 | 4.95 | 4.91 |
| success-text | `#166b2f` | 6.17 | 6.44 | 6.39 |
| warn | `#9a6700` | 4.54 | 4.74 | 4.70 |
| warn-text | `#7a5200` | 6.46 | 6.75 | 6.69 |
| info | `#7c4dcc` | 5.17 | 5.40 | 5.35 |
| info-text | `#6a3fb5` | 6.55 | 6.84 | 6.78 |
| line (divider) | `#c4c4c4` | 1.63 | 1.70 | 1.69 |
| line-strong | `#8f8f8f` | 3.02 | 3.15 | 3.13 |

Accent on `accent-contrast #ffffff`: 17.93. Semantic text on its 10% tint:
danger 5.46, success 5.41, warn 5.72, info 5.73.

### Token contrast (dark)

Against `bg #292d3e` / `panel #2f3347` / `raised #2c3043`:

| token | value | bg | panel | raised |
| --- | --- | --- | --- | --- |
| ink | `#f6f6f6` | 12.62 | 11.53 | 12.06 |
| muted | `#c0c0c0` | 7.50 | 6.85 | 7.17 |
| faint | `#b2b2b2` | 6.43 | 5.88 | 6.15 |
| accent | `#dedede` | 10.14 | 9.26 | 9.69 |
| danger-text | `#ff9e9e` | 6.91 | 6.31 | 6.60 |
| success-text | `#56d364` | 7.08 | 6.47 | 6.76 |
| warn-text | `#e3b341` | 7.01 | 6.40 | 6.70 |
| info-text | `#c4a7ff` | 6.70 | 6.12 | 6.41 |
| line (divider) | `#525a7d` | 2.03 | 1.85 | 1.94 |
| line-strong | `#7480aa` | 3.52 | 3.21 | 3.36 |

Accent on `accent-contrast #080808`: 14.89. Semantic marker colors on bg:
danger 4.07, success 5.37, warn 5.41, info 4.07 (all ≥3).

### Before/after page audit

Automated direct-text audit at 1440 and 700, light and dark, every page
(monitor/role/log/command, saves, mods, Settings, plugins):

- Before: light semantic badges 4.01–4.36; chart legend blue 4.25.
- After: those become 5.41–5.72 and 5.51 respectively; all pages report **0**
  visible text nodes below 4.5 in both themes at both widths.
- Item dialog text also audited in both themes: 0 failures.
- Disabled master checkbox remains readable (opacity 0.8) and was included.

Primary/secondary/nav/tab readings: primary accent/on-accent 17.93 light /
14.89 dark; selected nav text 17.78/10.22 vs unselected 8.27/7.50; selected
indicator 16.73/10.14; active tab 17.93/14.89.

## Behavior verification

- Theme: topbar is one 3-way RubberSegment (系统/浅色/深色). Light/dark persist;
  system clears `dstjit.theme`, reloads as system, and follows
  `prefers-color-scheme` live. 700px group is 144px wide, right edge 679px, no
  wrap/overflow.
- Dialog: flex-centered; at 1440 long 560px/short 440px both center exactly at
  (720,500); at 700 both center at (350,450), long 560px leaves 70px margins.
  Esc/backdrop do not close; content scrolls internally.
- LineSidebar: 4 keyboard-focusable buttons, active `aria-current`, Enter navigates;
  bottom settings + v0.1.0 remain.
- Stepper: change log level, next through 3 steps, final save shows 已保存 +
  restart required. 3 group headings present.
- ScrollStack: 3 save config cards; page itself has no scrollbar, left/right panes
  scroll internally.
- SwipeRow: at 700, 4 mod rows and 3 player rows; swipe reveals 下载/删除 and
  操作/踢出; desktop still renders the table and inline buttons.
- Press scaling removed from GlideSelect, SpringCheck, RubberSegment, SwipeToast,
  SwipeRow actions, and shared Button/IconButton. Menus, thumb glide, selection
  and hover states remain.
- Effects off: `dstjit.effects=0`, MagicBento `data-motion` count 0, ScrollStack
  count 0. Reduced-motion context: same static result.
- No overall page scrollbar at 1440 or 700 for monitor/saves; 700 scrollWidth=700.
- Real backend 18087 smoke: MagicBento 3 cells, LineSidebar 4 items, theme group 1,
  Settings Stepper + GlideSelect, 2 ScrollStack cards, no page errors.
- Real `/api/items` catalog (3460 entries) rendered in the item dialog in ~1.1s;
  wheel scroll settled in <300ms; `content-visibility: auto` keeps off-screen
  tiles cheap and no per-tile animation is applied.

## Build

```text
dist/index.html                 0.67 kB
dist/assets/index-5Lq4hJz0.css 83.18 kB
dist/assets/index-aaLri1CY.js   1057.56 kB / gzip 318.78 kB
```

`npm run lint`: 0 errors / 0 warnings.
