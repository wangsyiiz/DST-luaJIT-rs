import { cn } from '../../lib/format'
import { StatusDot, type Tone } from './Badge'

export type TabItem = {
  value: string
  label: string
  badge?: string
  dot?: Extract<Tone, 'success' | 'neutral' | 'warn' | 'danger' | 'info'>
  pulse?: boolean
}

export function SegmentedTabs({
  items,
  value,
  onChange,
  ariaLabel,
  className,
}: {
  items: TabItem[]
  value: string
  onChange: (next: string) => void
  ariaLabel: string
  className?: string
}) {
  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      className={cn(
        'inline-flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg border border-line bg-transparent p-0.5',
        className,
      )}
    >
      {items.map((item) => {
        const active = item.value === value
        return (
          <button
            key={item.value}
            type="button"
            role="tab"
            aria-selected={active}
            onClick={() => onChange(item.value)}
            className={cn(
              'inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-sm whitespace-nowrap transition-colors',
              active
                ? 'bg-accent font-medium text-on-accent shadow-sm'
                : 'text-muted hover:bg-hover/30 hover:text-ink',
            )}
          >
            {item.dot ? <StatusDot tone={item.dot} pulse={item.pulse} /> : null}
            {item.label}
            {item.badge ? (
              <span className={cn('text-xs', active ? 'text-on-accent/70' : 'text-faint')}>
                {item.badge}
              </span>
            ) : null}
          </button>
        )
      })}
    </div>
  )
}
