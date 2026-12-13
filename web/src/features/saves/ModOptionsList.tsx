import type { JsonValue } from '../../lib/api/types'
import type { NormalizedOption } from '../../lib/modOptions'
import { Checkbox, NumberInput, Select, TextInput, Toggle } from '../../components/ui/Field'

export function ModOptionsList({
  prefix,
  options,
  values,
  disabled,
  onChange,
}: {
  prefix: string
  options: NormalizedOption[]
  values: Record<string, JsonValue | undefined>
  disabled: boolean
  onChange: (key: string, value: JsonValue) => void
}) {
  return options.map((option, index) =>
    option.divider ? (
      <div
        key={`${option.key}:${index}`}
        className="flex items-center gap-2 py-1.5"
        data-mod-divider="true"
      >
        {option.title ? (
          <>
            <hr className="h-px flex-1 border-0 bg-line" />
            <span className="text-xs font-medium tracking-wide text-faint">{option.title}</span>
            <hr className="h-px flex-1 border-0 bg-line" />
          </>
        ) : (
          <hr className="h-px w-full border-0 bg-line" />
        )}
      </div>
    ) : (
      <OptionField
        key={`${option.key}:${index}`}
        prefix={prefix}
        option={option}
        value={values[option.key]}
        disabled={disabled}
        onChange={(next) => onChange(option.key, next)}
      />
    ),
  )
}

function OptionField({
  prefix,
  option,
  value,
  disabled,
  onChange,
}: {
  prefix: string
  option: NormalizedOption
  value: JsonValue | undefined
  disabled: boolean
  onChange: (next: JsonValue) => void
}) {
  const label = option.label || option.name || option.key
  const id = `mod-option-${prefix}-${option.key.replace(/[^a-zA-Z0-9_-]/g, '-')}`
  const range = option.range ?? {
    min: option.min ?? undefined,
    max: option.max ?? undefined,
  }

  let control
  if (option.kind === 'boolean') {
    control = (
      <div className="flex h-8 items-center gap-2">
        <Toggle
          id={id}
          checked={Boolean(value)}
          onChange={onChange}
          disabled={disabled}
          label={label}
        />
        <span className="text-sm text-muted">{value ? '开' : '关'}</span>
      </div>
    )
  } else if (option.kind === 'number') {
    control = (
      <NumberInput
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        min={range.min ?? undefined}
        max={range.max ?? undefined}
        step="any"
        disabled={disabled}
        onChange={(event) => {
          const text = event.target.value
          onChange(text === '' ? '' : Number(text))
        }}
      />
    )
  } else if (option.kind === 'select') {
    control = (
      <Select
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        onChange={(event) => onChange(event.target.value)}
        disabled={disabled}
      >
        {option.choices.map((choice) => (
          <option key={choice.value} value={choice.value}>
            {choice.label}
          </option>
        ))}
      </Select>
    )
  } else if (option.kind === 'multi') {
    const selected = Array.isArray(value)
      ? value.map(String)
      : typeof value === 'string' && value
        ? [value]
        : []
    control = (
      <div className="flex flex-wrap items-center gap-3">
        {option.choices.map((choice) => (
          <Checkbox
            key={choice.value}
            checked={selected.includes(choice.value)}
            disabled={disabled}
            onChange={(next) =>
              onChange(
                next
                  ? [...selected, choice.value]
                  : selected.filter((item) => item !== choice.value),
              )
            }
            label={choice.label}
          />
        ))}
      </div>
    )
  } else {
    control = (
      <TextInput
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        onChange={(event) => onChange(event.target.value)}
        disabled={disabled}
      />
    )
  }

  return (
    <div className="flex flex-col gap-1.5 sm:flex-row sm:items-center sm:gap-4">
      <div className="min-w-0 sm:w-[38%] sm:shrink-0">
        <label htmlFor={id} className="text-sm font-medium break-words text-ink">
          {label}
        </label>
        {option.key !== label ? (
          <code className="ml-1.5 font-mono text-xs break-all text-faint">{option.key}</code>
        ) : null}
      </div>
      <div className="flex min-w-0 flex-1 items-center justify-end">{control}</div>
    </div>
  )
}
