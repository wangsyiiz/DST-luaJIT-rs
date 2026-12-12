import type { ReactNode } from 'react'
import { cn } from '../../lib/format'
import { AlertIcon, LogoMark } from '../icons'
import { Button } from './Button'
import { Spinner } from './Spinner'

export function EmptyState({
  title,
  description,
  action,
  icon,
  className,
  id,
}: {
  title: string
  description?: ReactNode
  action?: ReactNode
  icon?: ReactNode
  className?: string
  id?: string
}) {
  return (
    <div
      id={id}
      className={cn(
        'state-grid relative grid place-items-center gap-2.5 rounded-lg px-6 py-10 text-center',
        className,
      )}
    >
      <div className="text-faint opacity-60">{icon ?? <LogoMark size={44} />}</div>
      <p className="font-brand text-lg text-ink">{title}</p>
      {description ? <p className="max-w-md text-sm text-muted">{description}</p> : null}
      {action ? <div className="mt-1">{action}</div> : null}
    </div>
  )
}

export function ErrorBanner({
  message,
  onRetry,
  className,
}: {
  message: string
  onRetry?: () => void
  className?: string
}) {
  return (
    <div
      role="alert"
      className={cn(
        'flex items-start gap-2.5 rounded-lg border border-danger/35 border-l-[3px] bg-transparent px-3.5 py-2.5 text-base text-ink',
        className,
      )}
    >
      <AlertIcon size={15} className="mt-0.5 shrink-0 text-danger-text" />
      <span className="min-w-0 flex-1 break-words select-text">{message}</span>
      {onRetry ? (
        <Button size="sm" variant="ghost" onClick={onRetry} className="shrink-0">
          重试
        </Button>
      ) : null}
    </div>
  )
}

export function ErrorState({
  title = '读取失败',
  message,
  onRetry,
  id,
}: {
  title?: string
  message: string
  onRetry?: () => void
  id?: string
}) {
  return (
    <div id={id} className="grid place-items-center gap-2 px-6 py-10 text-center" role="alert">
      <AlertIcon size={26} className="text-danger-text" />
      <p className="text-md font-semibold text-ink">{title}</p>
      <p className="max-w-xl text-sm break-words text-muted">{message}</p>
      {onRetry ? (
        <Button variant="secondary" size="sm" className="mt-1" onClick={onRetry}>
          重新加载
        </Button>
      ) : null}
    </div>
  )
}

export function LoadingBlock({ label = '读取中…' }: { label?: string }) {
  return (
    <div className="flex items-center justify-center gap-2 px-6 py-10 text-sm text-muted">
      <Spinner size={15} />
      {label}
    </div>
  )
}

export function SkeletonRows({ rows = 4 }: { rows?: number }) {
  return (
    <div aria-busy="true" aria-label="加载中" className="divide-y divide-line">
      {Array.from({ length: rows }, (_, index) => (
        <div key={index} className="flex h-10 items-center gap-3 px-3.5">
          <span className="h-2.5 w-1/4 animate-pulse rounded bg-hover" />
          <span className="h-2.5 w-1/3 animate-pulse rounded bg-hover" />
          <span className="ml-auto h-2.5 w-16 animate-pulse rounded bg-hover" />
        </div>
      ))}
    </div>
  )
}
