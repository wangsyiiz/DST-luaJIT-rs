import type { ButtonHTMLAttributes, ReactNode, Ref } from 'react'
import { cn } from '../../lib/format'
import { Spinner } from './Spinner'

type Variant = 'primary' | 'secondary' | 'ghost' | 'danger'
type Size = 'sm' | 'md'

const GLASS =
  '[backdrop-filter:var(--action-control-blur)] [-webkit-backdrop-filter:var(--action-control-blur)] [box-shadow:var(--action-control-inset)]'

const MOTION =
  '[transition:background-color_150ms_var(--ease-out),border-color_150ms_var(--ease-out),color_150ms_var(--ease-out),box-shadow_150ms_var(--ease-out),opacity_150ms_var(--ease-out),transform_150ms_var(--ease-spring)] active:[transform:scale(var(--press-scale))]'

const PRIMARY_MOTION = 'transition-[background-color,border-color,opacity] duration-150'

const SURFACE =
  'border-[color:var(--action-control-border)] bg-[var(--action-control-bg)]'

const VARIANTS: Record<Variant, string> = {
  primary:
    'border-transparent bg-[var(--accent)] text-on-accent hover:opacity-90 active:opacity-80',
  secondary: `${SURFACE} ${GLASS} text-ink hover:bg-[var(--action-control-hover)]`,
  ghost: `${SURFACE} ${GLASS} text-muted hover:bg-[var(--action-control-hover)] hover:text-ink`,
  danger: `${SURFACE} ${GLASS} text-danger-text hover:bg-[color-mix(in_srgb,var(--danger)_10%,transparent)]`,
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
  ref?: Ref<HTMLButtonElement>
}

export function Button({
  variant = 'secondary',
  size = 'md',
  loading = false,
  icon,
  ref,
  disabled,
  className,
  children,
  type = 'button',
  ...rest
}: ButtonProps) {
  return (
    <button
      ref={ref}
      type={type}
      disabled={disabled || loading}
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-lg border font-medium whitespace-nowrap select-none',
        variant === 'primary' ? PRIMARY_MOTION : MOTION,
        'disabled:cursor-not-allowed disabled:opacity-50',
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
        'inline-flex size-8 items-center justify-center rounded-lg border text-muted hover:bg-[var(--action-control-hover)] hover:text-ink disabled:pointer-events-none disabled:opacity-40',
        SURFACE,
        GLASS,
        MOTION,
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  )
}
