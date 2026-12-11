import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { NavLink, Outlet, useLocation } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import {
  ArchiveIcon,
  ClockIcon,
  LogoMark,
  MonitorIcon,
  PlugIcon,
  PuzzleIcon,
  SettingsIcon,
} from '../components/icons'
import { ThemeSwitch } from '../components/ui/ThemeSwitch'
import { CursorBackdrop } from '../components/ui/CursorBackdrop'
import { Toggle } from '../components/ui/Field'
import { cn } from '../lib/format'
import { MOCK_ENABLED, MOCK_CHANGED_EVENT, isMockFailEnabled, setMockFailEnabled } from '../mocks/control'
import { useEffects } from './effects'
import { useCursorFx } from './cursorFx'

const NAV = [
  { to: '/', label: '监控', icon: MonitorIcon, end: true },
  { to: '/mods', label: '模组', icon: PuzzleIcon },
  { to: '/saves', label: '存档', icon: ArchiveIcon },
  { to: '/schedules', label: '定时任务', icon: ClockIcon },
  { to: '/plugins', label: '插件', icon: PlugIcon },
]

export function AppShell() {
  return (
    <div className="grid h-screen grid-cols-1 grid-rows-[52px_auto_minmax(0,1fr)] gap-2 bg-canvas p-2 min-[901px]:grid-cols-[232px_minmax(0,1fr)] min-[901px]:grid-rows-[52px_minmax(0,1fr)]">
      <CursorBackdrop />
      <Topbar />
      <Sidebar />
      <MobileNav />
      <main className="relative z-10 min-h-0 min-w-0 overflow-hidden rounded-xl border border-line bg-transparent">
        <Outlet />
      </main>
    </div>
  )
}

function Brand() {
  return (
    <NavLink
      to="/"
      className="flex min-w-0 items-center gap-2.5 whitespace-nowrap text-ink"
      aria-label="DSTJIT Console 首页"
    >
      <LogoMark size={24} className="shrink-0 text-ink" />
      <span className="min-w-0 truncate text-md font-semibold tracking-[0.16em]">DSTJIT</span>
      <span className="min-w-0 truncate text-xs font-medium tracking-[0.18em] text-faint uppercase">
        CONSOLE
      </span>
    </NavLink>
  )
}

function Topbar() {
  return (
    <header className="relative z-10 col-span-1 flex min-w-0 items-center gap-3 rounded-xl border border-line bg-transparent px-3 min-[901px]:col-span-2">
      <Brand />
      <div className="ml-auto flex shrink-0 items-center gap-1.5">
        {MOCK_ENABLED ? <MockChip /> : null}
        <CursorFxSwitch />
        <ThemeSwitch />
      </div>
    </header>
  )
}

function CursorFxSwitch() {
  const effects = useEffects()
  const cursorFx = useCursorFx()
  const disabled = !effects.motionEnabled
  const title = disabled
    ? '光标特效不可用：全局「动效」已关闭，或系统开启了减少动态效果'
    : cursorFx.enabled
      ? '关闭光标特效（SplashCursor）'
      : '打开光标特效（SplashCursor）'
  return (
    <span className="mr-1 inline-flex items-center" title={title}>
      <Toggle
        checked={cursorFx.enabled}
        onChange={cursorFx.setEnabled}
        disabled={disabled}
        label={disabled ? '光标特效（不可用：全局动效已关闭或系统减少动态效果）' : '光标特效'}
      />
    </span>
  )
}

function MockChip() {
  const queryClient = useQueryClient()
  const [fail, setFail] = useState(isMockFailEnabled)

  useEffect(() => {
    function onChange(event: Event) {
      const detail = (event as CustomEvent<boolean>).detail
      setFail(Boolean(detail))
    }
    window.addEventListener(MOCK_CHANGED_EVENT, onChange)
    return () => window.removeEventListener(MOCK_CHANGED_EVENT, onChange)
  }, [])

  function toggle() {
    const next = !fail
    setMockFailEnabled(next)
    setFail(next)
    void queryClient.invalidateQueries()
  }

  return (
    <button
      type="button"
      onClick={toggle}
      title={fail ? '正在模拟后端 500，点击恢复' : '点击模拟后端 500'}
      className={cn(
        'inline-flex h-6 items-center gap-1 rounded-md border px-1.5 font-mono text-xs tracking-wide transition-colors',
        fail
          ? 'border-danger/40 bg-danger/10 text-danger-text'
          : 'border-line bg-transparent text-faint hover:text-ink',
      )}
    >
      <span className={cn('size-1.5 rounded-full', fail ? 'bg-danger' : 'bg-success')} />
      MOCK{fail ? ' 500' : ''}
    </button>
  )
}

function Sidebar() {
  const location = useLocation()
  const effects = useEffects()
  const activeIndex = NAV.findIndex((item) =>
    item.end ? location.pathname === item.to : location.pathname.startsWith(item.to),
  )
  const listRef = useRef<HTMLDivElement | null>(null)
  const itemRefs = useRef<(HTMLAnchorElement | null)[]>([])
  const [marker, setMarker] = useState({ top: 0, height: 0 })

  useLayoutEffect(() => {
    const measure = () => {
      const item = itemRefs.current[activeIndex >= 0 ? activeIndex : 0]
      if (!item) return
      setMarker({ top: item.offsetTop + 7, height: Math.max(0, item.offsetHeight - 14) })
    }
    measure()
    const list = listRef.current
    if (!list) return undefined
    const observer = new ResizeObserver(measure)
    observer.observe(list)
    return () => observer.disconnect()
  }, [activeIndex])

  return (
    <aside className="relative z-10 hidden min-h-0 flex-col gap-1 overflow-auto rounded-xl border border-line bg-transparent p-2 min-[901px]:flex">
      <nav ref={listRef} aria-label="主导航" className="relative flex w-full flex-col gap-1">
        <span
          aria-hidden="true"
          className={cn(
            'pointer-events-none absolute left-0 w-[3px] rounded-full bg-accent',
            effects.motionEnabled && 'transition-[top,height] duration-200',
          )}
          style={{ top: marker.top, height: marker.height }}
        />
        {NAV.map(({ to, label, icon: Icon, end }, index) => (
          <NavLink
            key={to}
            to={to}
            end={end}
            ref={(element) => {
              itemRefs.current[index] = element
            }}
            className={({ isActive }) =>
              cn(
                'flex h-9 min-w-0 items-center gap-2.5 rounded-lg px-2 text-sm transition-colors',
                isActive
                  ? 'bg-hover/60 font-semibold text-ink'
                  : 'text-muted hover:bg-hover/25 hover:text-ink',
              )
            }
          >
            <Icon size={16} className="shrink-0" />
            <span className="truncate">{label}</span>
          </NavLink>
        ))}
      </nav>

      <div className="mt-auto border-t border-line pt-2">
        <div className="flex items-center gap-2 px-1">
          <NavLink
            to="/settings"
            className={({ isActive }) =>
              cn(
                'relative inline-flex min-h-8 items-center gap-2 rounded-lg border px-2 text-sm transition-colors',
                isActive &&
                  "border-line bg-hover/70 font-semibold text-ink before:absolute before:top-1.5 before:bottom-1.5 before:left-0 before:w-[3px] before:rounded-full before:bg-accent before:content-['']",
                !isActive &&
                  'border-transparent text-muted hover:bg-hover/25 hover:text-ink',
              )
            }
          >
            <SettingsIcon size={14} />
            设置
          </NavLink>
          <span className="font-mono text-xs text-faint">v0.1.0</span>
        </div>
      </div>
    </aside>
  )
}

function MobileNav() {
  return (
    <nav
      aria-label="主导航"
      className="relative z-10 flex items-center gap-1 overflow-x-auto rounded-xl border border-line bg-transparent p-1.5 min-[901px]:hidden"
    >
      {NAV.map(({ to, label, icon: Icon, end }) => (
        <NavLink
          key={to}
          to={to}
          end={end}
          className={({ isActive }) =>
            cn(
              'inline-flex h-8 flex-1 items-center justify-center gap-1.5 rounded-lg border-b-2 border-transparent px-2 text-sm whitespace-nowrap transition-colors',
              isActive
                ? 'border-accent bg-hover/70 font-semibold text-ink'
                : 'border-transparent text-muted hover:bg-hover/25 hover:text-ink',
            )
          }
        >
          <Icon size={14} />
          {label}
        </NavLink>
      ))}
      <NavLink
        to="/settings"
        className={({ isActive }) =>
          cn(
            'inline-flex h-8 items-center justify-center gap-1.5 rounded-lg border-b-2 border-transparent px-2 text-sm whitespace-nowrap transition-colors',
            isActive
              ? 'border-accent bg-hover/70 font-semibold text-ink'
              : 'border-transparent text-muted hover:bg-hover/25 hover:text-ink',
          )
        }
        aria-label="设置"
        title="设置"
      >
        <SettingsIcon size={14} />
      </NavLink>
    </nav>
  )
}
