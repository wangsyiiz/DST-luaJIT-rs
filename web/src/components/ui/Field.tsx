import type { InputHTMLAttributes, ReactNode, SelectHTMLAttributes } from 'react'
import { cn } from '../../lib/format'
import { AlertIcon, ChevronDownIcon } from '../icons'

export function Field({
  label,
  hint,
  error,
  danger,
  readonly,
  children,
  htmlFor,
  className,
}: {
  label: ReactNode
  hint?: ReactNode
  error?: string | null
  danger?: boolean
  readonly?: boolean
  children: ReactNode
  htmlFor?: string
  className?: string
}) {
  return (
    <div className={cn('grid gap-1.5', className)}>
      <div className="flex flex-wrap items-center gap-1.5">
        <label htmlFor={htmlFor} className="text-sm font-medium text-ink">
          {label}
        </label>
        {readonly ? (
          <span className="rounded border border-line px-1 py-px text-xs text-faint">只读</span>
        ) : null}
        {danger ? (
          <span className="rounded border border-danger/30 bg-danger/10 px-1 py-px text-xs text-danger-text">
            危险
          </span>
        ) : null}
      </div>
      {children}
      {error ? (
        <p className="flex items-center gap-1 text-sm text-danger-text" role="alert">
          <AlertIcon size={12} />
          {error}
        </p>
      ) : hint ? (
        <p className="text-sm text-faint">{hint}</p>
      ) : null}
    </div>
  )
}

const CONTROL =
  'w-full rounded-lg border border-line-strong bg-transparent px-2.5 text-base text-ink transition-colors placeholder:text-faint hover:border-line focus:border-accent focus:outline-none disabled:cursor-not-allowed disabled:opacity-55'
const CONTROL_SIZE = {
  sm: 'h-6 text-xs',
  md: 'h-8 text-base',
} as const

export function TextInput({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={cn(CONTROL, CONTROL_SIZE.md, className)} {...props} />
}

export function NumberInput({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input type="number" className={cn(CONTROL, CONTROL_SIZE.md, 'tnum', className)} {...props} />
}

export function Select({
  className,
  wrapperClassName,
  size = 'md',
  children,
  ...props
}: Omit<SelectHTMLAttributes<HTMLSelectElement>, 'size'> & {
  size?: 'sm' | 'md'
  wrapperClassName?: string
}) {
  return (
    <span className={cn('relative block', wrapperClassName ?? 'w-full')}>
      <select
        className={cn(
          CONTROL,
          CONTROL_SIZE[size],
          'cursor-pointer appearance-none pr-8',
          className,
        )}
        {...props}
      >
        {children}
      </select>
      <ChevronDownIcon
        size={13}
        className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-faint"
      />
    </span>
  )
}

export function Toggle({
  checked,
  onChange,
  disabled,
  label,
  id,
}: {
  checked: boolean
  onChange: (next: boolean) => void
  disabled?: boolean
  label?: string
  id?: string
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        'relative inline-flex h-[22px] w-[38px] shrink-0 items-center rounded-full border transition-colors duration-150',
        checked
          ? 'border-transparent bg-accent'
          : 'border-line-strong bg-transparent',
        disabled && 'cursor-not-allowed opacity-50',
      )}
    >
      <span
        className={cn(
          'inline-block size-4 rounded-full shadow-sm transition-transform duration-150',
          checked
            ? 'translate-x-[18px] bg-on-accent'
            : 'translate-x-[3px] bg-muted',
        )}
      />
    </button>
  )
}

export function Checkbox({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean
  onChange: (next: boolean) => void
  label: ReactNode
  disabled?: boolean
}) {
  return (
    <label className={cn('inline-flex items-center gap-2 text-base text-ink', disabled && 'opacity-55')}>
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.target.checked)}
        className="size-3.5 accent-[var(--accent)]"
      />
      {label}
    </label>
  )
}
