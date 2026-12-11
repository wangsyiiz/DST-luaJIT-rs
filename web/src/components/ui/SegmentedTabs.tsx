import { cn } from '../../lib/format'

export type TabItem = { value: string; label: string; badge?: string }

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
        'inline-flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg border border-line bg-raised p-0.5',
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
                ? 'bg-surface text-ink shadow-sm'
                : 'text-muted hover:bg-hover hover:text-ink',
            )}
          >
            {item.label}
            {item.badge ? <span className="text-xs text-faint">{item.badge}</span> : null}
          </button>
        )
      })}
    </div>
  )
}
