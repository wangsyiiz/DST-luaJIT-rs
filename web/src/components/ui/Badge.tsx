import type { ReactNode } from 'react'
import { cn } from '../../lib/format'

export type Tone = 'neutral' | 'success' | 'danger' | 'warn' | 'info' | 'accent'

const TONES: Record<Tone, string> = {
  neutral: 'border-line bg-transparent text-muted',
  success: 'border-success/30 bg-success/10 text-success-text',
  danger: 'border-danger/35 bg-danger/10 text-danger-text',
  warn: 'border-warn/35 bg-warn/10 text-warn-text',
  info: 'border-info/35 bg-info/10 text-info-text',
  accent: 'border-line-strong bg-hover/40 text-ink',
}

export function Badge({
  tone = 'neutral',
  children,
  className,
}: {
  tone?: Tone
  children: ReactNode
  className?: string
}) {
  return (
    <span
      className={cn(
        'inline-flex h-[20px] items-center gap-1 rounded-md border px-1.5 text-xs font-medium whitespace-nowrap',
        TONES[tone],
        className,
      )}
    >
      {children}
    </span>
  )
}

const DOTS: Record<Exclude<Tone, 'neutral' | 'accent'>, string> = {
  success: 'bg-success',
  danger: 'bg-danger',
  warn: 'bg-warn',
  info: 'bg-info',
}

export function StatusDot({
  tone = 'neutral',
  pulse = false,
  className,
}: {
  tone?: Tone
  pulse?: boolean
  className?: string
}) {
  return (
    <span
      className={cn(
        'inline-block size-[7px] shrink-0 rounded-full',
        tone === 'neutral' || tone === 'accent' ? 'bg-faint' : DOTS[tone],
        pulse && 'animate-pulse-soft',
        className,
      )}
    />
  )
}
