import {
  Children,
  isValidElement,
  type ChangeEvent,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from 'react'
import { cn } from '../../lib/format'
import { AlertIcon } from '../icons'
import GlideSelect, { type GlideSelectOption } from '../rb/GlideSelect'
import SpringCheck from '../rb/SpringCheck'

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

export function Textarea({ className, ...props }: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return (
    <textarea
      className={cn(CONTROL, 'scroll-slim min-h-[120px] resize-y py-2 leading-[1.6]', className)}
      {...props}
    />
  )
}

export function Select({
  className,
  wrapperClassName,
  size = 'md',
  children,
  value,
  defaultValue,
  onChange,
  disabled,
  placement,
  align,
  ...props
}: Omit<SelectHTMLAttributes<HTMLSelectElement>, 'size'> & {
  size?: 'sm' | 'md'
  wrapperClassName?: string
  placement?: 'top' | 'bottom'
  align?: 'left' | 'right'
}) {
  const options = optionsFromChildren(children)
  const current = Array.isArray(value) ? String(value[0] ?? '') : value === undefined ? undefined : String(value)
  const initial =
    Array.isArray(defaultValue)
      ? String(defaultValue[0] ?? '')
      : defaultValue === undefined
        ? undefined
        : String(defaultValue)
  return (
    <GlideSelect
      options={options}
      value={current}
      defaultValue={initial}
      onChange={(next) => {
        onChange?.({
          target: { value: next },
        } as ChangeEvent<HTMLSelectElement>)
      }}
      disabled={disabled}
      size={size}
      placement={placement}
      align={align}
      radius={12}
      menuWidth={220}
      accentColor="var(--accent)"
      surfaceColor="var(--surface)"
      highlightColor="var(--hover)"
      textColor="var(--text)"
      ariaLabel={typeof props['aria-label'] === 'string' ? props['aria-label'] : undefined}
      triggerId={props.id}
      className={cn('rb-glide-select', wrapperClassName ?? 'w-full', className)}
    />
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
    <SpringCheck
      checked={checked}
      onChange={onChange}
      disabled={disabled}
      label={label}
      ariaLabel={typeof label === 'string' ? label : undefined}
      boxSize={16}
      boxRadius={4}
      fontSize={13}
      color="var(--text)"
      fillColor="var(--accent)"
      checkColor="var(--accent-contrast)"
      strike="none"
      bounce={0.15}
      doneOpacity={1}
      className="rb-spring-check"
    />
  )
}

function optionsFromChildren(children: ReactNode): GlideSelectOption[] {
  const result: GlideSelectOption[] = []
  Children.forEach(children, (child) => {
    if (typeof child === 'string' || typeof child === 'number') {
      const text = String(child)
      result.push({ value: text, label: text })
      return
    }
    if (!isValidElement(child)) return
    const props = child.props as { value?: unknown; children?: ReactNode }
    const label: ReactNode =
      props.children ?? (props.value === undefined ? '' : String(props.value))
    const value = props.value === undefined ? String(label) : String(props.value)
    result.push({ value, label })
  })
  return result
}
