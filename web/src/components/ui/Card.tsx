import type { ReactNode } from 'react'
import { cn } from '../../lib/format'

export function Card({
  className,
  children,
  as: Tag = 'section',
}: {
  className?: string
  children: ReactNode
  as?: 'section' | 'div' | 'article'
}) {
  return (
    <Tag className={cn('rounded-xl border border-line bg-transparent', className)}>{children}</Tag>
  )
}

export function CardHeader({
  title,
  subtitle,
  aside,
  className,
}: {
  title: ReactNode
  subtitle?: ReactNode
  aside?: ReactNode
  className?: string
}) {
  return (
    <header
      className={cn(
        'flex min-h-11 items-center justify-between gap-3 border-b border-line px-3.5 py-2',
        className,
      )}
    >
      <div className="min-w-0">
        <h2 className="truncate text-md font-semibold tracking-tight text-ink">{title}</h2>
        {subtitle === undefined ? null : (
          <p className="mt-0.5 truncate text-xs text-faint">{subtitle}</p>
        )}
      </div>
      {aside === undefined ? null : <div className="flex shrink-0 items-center gap-2">{aside}</div>}
    </header>
  )
}
