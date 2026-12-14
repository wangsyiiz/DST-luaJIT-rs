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

export function SkeletonRows({ rows = 4, animated = true }: { rows?: number; animated?: boolean }) {
  return (
    <div aria-busy="true" aria-label="加载中" className="divide-y divide-line">
      {Array.from({ length: rows }, (_, index) => (
        <div key={index} className="flex h-10 items-center gap-3 px-3.5">
          <span className={cn('h-2.5 w-1/4 rounded bg-hover', animated && 'animate-pulse')} />
          <span className={cn('h-2.5 w-1/3 rounded bg-hover', animated && 'animate-pulse')} />
          <span className={cn('ml-auto h-2.5 w-16 rounded bg-hover', animated && 'animate-pulse')} />
        </div>
      ))}
    </div>
  )
}
