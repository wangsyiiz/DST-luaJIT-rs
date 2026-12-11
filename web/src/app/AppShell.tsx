import { useEffect, useState } from 'react'
import { NavLink, Outlet, useLocation, useNavigate } from 'react-router-dom'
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
import LineSidebar from '../components/rb/LineSidebar/LineSidebar'
import { cn } from '../lib/format'
import { MOCK_ENABLED, MOCK_CHANGED_EVENT, isMockFailEnabled, setMockFailEnabled } from '../mocks/control'
import { useEffects } from './effects'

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
        <ThemeSwitch />
      </div>
    </header>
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
  const navigate = useNavigate()
  const effects = useEffects()
  const activeIndex = NAV.findIndex((item) =>
    item.end ? location.pathname === item.to : location.pathname.startsWith(item.to),
  )
  return (
    <aside className="relative z-10 hidden min-h-0 flex-col gap-1 overflow-auto rounded-xl border border-line bg-transparent p-2 min-[901px]:flex">
      <LineSidebar
        key={activeIndex}
        items={NAV.map((item) => item.label)}
        defaultActive={activeIndex >= 0 ? activeIndex : 0}
        onItemClick={(index) => navigate(NAV[index]?.to ?? '/')}
        ariaLabel="主导航"
        accentColor="var(--accent)"
        textColor="var(--text-muted)"
        markerColor="var(--border-strong)"
        showIndex={false}
        fontSize={0.8125}
        itemGap={4}
        markerLength={14}
        proximityRadius={effects.motionEnabled ? 80 : 0}
        maxShift={effects.motionEnabled ? 4 : 0}
        smoothing={effects.motionEnabled ? 100 : 1}
        className="w-full"
      />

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
