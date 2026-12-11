import { useEffect, useState } from 'react'
import { NavLink, Outlet } from 'react-router-dom'
import { useQueryClient } from '@tanstack/react-query'
import {
  ArchiveIcon,
  LaptopIcon,
  LogoMark,
  MonitorIcon,
  MoonIcon,
  PowerIcon,
  PuzzleIcon,
  SettingsIcon,
  SunIcon,
} from '../components/icons'
import { IconButton } from '../components/ui/Button'
import { cn } from '../lib/format'
import { MOCK_ENABLED, MOCK_CHANGED_EVENT, isMockFailEnabled, setMockFailEnabled } from '../mocks/control'
import { useTheme } from './theme-context'

const NAV = [
  { to: '/', label: '监控', icon: MonitorIcon, end: true },
  { to: '/control', label: '启停', icon: PowerIcon },
  { to: '/mods', label: '模组', icon: PuzzleIcon },
  { to: '/saves', label: '存档', icon: ArchiveIcon },
]

export function AppShell() {
  return (
    <div className="grid h-screen grid-cols-1 grid-rows-[52px_auto_minmax(0,1fr)] gap-2 bg-canvas p-2 min-[901px]:grid-cols-[232px_minmax(0,1fr)] min-[901px]:grid-rows-[52px_minmax(0,1fr)]">
      <Topbar />
      <Sidebar />
      <MobileNav />
      <main className="min-h-0 min-w-0 overflow-hidden rounded-xl border border-line bg-panel">
        <Outlet />
      </main>
    </div>
  )
}

function Brand() {
  return (
    <NavLink to="/" className="flex min-w-0 items-center gap-2.5 text-ink" aria-label="DSTJIT Console 首页">
      <LogoMark size={26} className="shrink-0 text-ink" />
      <span className="flex min-w-0 flex-col leading-none">
        <span className="text-md font-semibold tracking-[0.16em]">DSTJIT</span>
        <span className="mt-1 text-xs tracking-[0.18em] text-faint uppercase">console</span>
      </span>
    </NavLink>
  )
}

function Topbar() {
  const theme = useTheme()
  const ThemeIcon = theme.mode === 'light' ? SunIcon : theme.mode === 'dark' ? MoonIcon : LaptopIcon
  const themeLabel =
    theme.mode === 'light' ? '浅色主题' : theme.mode === 'dark' ? '深色主题' : '跟随系统主题'

  return (
    <header className="col-span-1 flex min-w-0 items-center gap-3 rounded-xl border border-line bg-panel px-3 min-[901px]:col-span-2">
      <Brand />
      <div className="ml-auto flex items-center gap-1">
        {MOCK_ENABLED ? <MockChip /> : null}
        <IconButton label={themeLabel} onClick={theme.cycle}>
          <ThemeIcon size={15} />
        </IconButton>
        <NavLink
          to="/settings"
          aria-label="Settings"
          title="Settings"
          className={({ isActive }) =>
            cn(
              'inline-flex size-8 items-center justify-center rounded-lg border border-transparent text-muted transition-colors hover:bg-hover hover:text-ink',
              isActive && 'border-line bg-hover text-ink',
            )
          }
        >
          <SettingsIcon size={15} />
        </NavLink>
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
          : 'border-line bg-raised text-faint hover:text-ink',
      )}
    >
      <span className={cn('size-1.5 rounded-full', fail ? 'bg-danger' : 'bg-success')} />
      MOCK{fail ? ' 500' : ''}
    </button>
  )
}

function Sidebar() {
  return (
    <aside className="hidden min-h-0 flex-col gap-1 overflow-auto rounded-xl border border-line bg-panel p-2 min-[901px]:flex">
      <nav aria-label="主导航" className="flex flex-col gap-1">
        {NAV.map(({ to, label, icon: Icon, end }) => (
          <NavLink
            key={to}
            to={to}
            end={end}
            className={({ isActive }) =>
              cn(
                'flex min-h-9 items-center gap-2.5 rounded-lg border border-transparent px-3 text-base text-muted transition-[background,color,transform] duration-150 hover:bg-hover hover:text-ink',
                isActive && 'border-line bg-hover text-ink',
              )
            }
          >
            <Icon size={15} />
            {label}
          </NavLink>
        ))}
      </nav>
      <div className="mt-auto px-3 pt-3 pb-1">
        <p className="font-mono text-xs tracking-[0.08em] text-faint">v0.1.0 · linux x64</p>
        <p className="mt-1 text-xs text-faint">DST 专服 · VM 替换</p>
      </div>
    </aside>
  )
}

function MobileNav() {
  return (
    <nav
      aria-label="主导航"
      className="flex items-center gap-1 overflow-x-auto rounded-xl border border-line bg-panel p-1.5 min-[901px]:hidden"
    >
      {NAV.map(({ to, label, icon: Icon, end }) => (
        <NavLink
          key={to}
          to={to}
          end={end}
          className={({ isActive }) =>
            cn(
              'inline-flex h-8 flex-1 items-center justify-center gap-1.5 rounded-lg px-2 text-sm whitespace-nowrap transition-colors',
              isActive ? 'bg-hover text-ink' : 'text-muted hover:bg-hover hover:text-ink',
            )
          }
        >
          <Icon size={14} />
          {label}
        </NavLink>
      ))}
    </nav>
  )
}
