import type { ButtonHTMLAttributes, ReactNode } from 'react'
import { cn } from '../../lib/format'
import { Spinner } from './Spinner'

type Variant = 'primary' | 'secondary' | 'ghost' | 'danger'
type Size = 'sm' | 'md'

const VARIANTS: Record<Variant, string> = {
  primary:
    'border-transparent bg-accent text-on-accent hover:opacity-90 active:opacity-80',
  secondary:
    'border-line bg-surface text-ink hover:bg-hover hover:border-line-strong',
  ghost: 'border-transparent bg-transparent text-muted hover:bg-hover hover:text-ink',
  danger:
    'border-line bg-surface text-danger-text hover:bg-danger/10 hover:border-danger/40',
}

const SIZES: Record<Size, string> = {
  sm: 'h-7 px-2.5 text-sm gap-1.5',
  md: 'h-8 px-3 text-sm gap-2',
}

export type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: Variant
  size?: Size
  loading?: boolean
  icon?: ReactNode
}

export function Button({
  variant = 'secondary',
  size = 'md',
  loading = false,
  icon,
  disabled,
  className,
  children,
  type = 'button',
  ...rest
}: ButtonProps) {
  return (
    <button
      type={type}
      disabled={disabled || loading}
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-lg border font-medium whitespace-nowrap transition-[background-color,border-color,opacity,transform] duration-150 select-none',
        'disabled:cursor-not-allowed disabled:opacity-45 active:scale-[0.985]',
        VARIANTS[variant],
        SIZES[size],
        className,
      )}
      {...rest}
    >
      {loading ? <Spinner size={13} /> : icon}
      {children}
    </button>
  )
}

export function IconButton({
  label,
  className,
  children,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cn(
        'inline-flex size-8 items-center justify-center rounded-lg border border-transparent text-muted transition-colors duration-150 hover:bg-hover hover:text-ink active:scale-[0.97] disabled:pointer-events-none disabled:opacity-40',
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  )
}
