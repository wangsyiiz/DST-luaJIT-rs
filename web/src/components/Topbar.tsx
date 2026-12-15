import type { ReactNode } from 'react'
import { NavLink } from 'react-router-dom'
import { cn } from '../lib/format'
import { LogoMark } from './icons'
import { ThemeSwitch } from './ui/ThemeSwitch'

export function Brand({
  to = '/',
  label = 'DSTJIT Console 首页',
  className,
}: {
  to?: string
  label?: string
  className?: string
}) {
  return (
    <NavLink
      to={to}
      className={cn('flex min-w-0 items-center gap-2.5 whitespace-nowrap text-ink', className)}
      aria-label={label}
    >
      <LogoMark size={24} className="shrink-0 text-ink" />
      <span className="min-w-0 truncate text-md font-semibold tracking-[0.16em]">DSTJIT</span>
      <span className="min-w-0 truncate text-xs font-medium tracking-[0.18em] text-faint uppercase">
        CONSOLE
      </span>
    </NavLink>
  )
}

export function Topbar({
  middle,
  right,
  brandTo = '/',
  brandLabel,
  className,
  testId,
}: {
  middle?: ReactNode
  right?: ReactNode
  brandTo?: string
  brandLabel?: string
  className?: string
  testId?: string
}) {
  return (
    <header
      data-testid={testId}
      className={cn(
        'relative z-10 flex h-[52px] min-w-0 items-center gap-3 rounded-xl border border-line bg-transparent px-3',
        className,
      )}
    >
      <Brand to={brandTo} label={brandLabel} />
      {middle !== undefined ? (
        <div className="flex min-w-0 flex-1 items-center justify-center">{middle}</div>
      ) : null}
      <div className={cn('flex shrink-0 items-center gap-1.5', middle === undefined && 'ml-auto')}>
        {right}
        <ThemeSwitch />
      </div>
    </header>
  )
}
