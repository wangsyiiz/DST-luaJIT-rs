import type { ReactNode } from 'react'
import { cn } from '../../lib/format'
import { StatusDot, type Tone } from './Badge'
import RubberSegment from '../rb/RubberSegment'

export type TabItem = {
  value: string
  label: ReactNode
  ariaLabel?: string
  badge?: string
  dot?: Extract<Tone, 'success' | 'neutral' | 'warn' | 'danger' | 'info'>
  pulse?: boolean
  disabled?: boolean
}

export function SegmentedTabs({
  items,
  value,
  onChange,
  ariaLabel,
  disabled = false,
  className,
}: {
  items: TabItem[]
  value: string
  onChange: (next: string) => void
  ariaLabel: string
  disabled?: boolean
  className?: string
}) {
  return (
    <RubberSegment
      items={items.map((item) => ({
        value: item.value,
        ariaLabel: item.ariaLabel,
        disabled: item.disabled,
        label: (
          <span className="inline-flex items-center gap-1.5">
            {item.dot ? <StatusDot tone={item.dot} pulse={item.pulse} /> : null}
            {item.label}
            {item.badge ? <span className="text-xs opacity-70">{item.badge}</span> : null}
          </span>
        ),
      }))}
      value={value}
      onChange={(next) => onChange(next)}
      aria-label={ariaLabel}
      size="sm"
      radius={10}
      inset={2}
      draggable={false}
      disabled={disabled}
      trackColor="transparent"
      thumbColor="var(--accent)"
      textColor="var(--text-muted)"
      activeTextColor="var(--accent-contrast)"
      className={cn('max-w-full overflow-x-auto border border-line', className)}
    />
  )
}
