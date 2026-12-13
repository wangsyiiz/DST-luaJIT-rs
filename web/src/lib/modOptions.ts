import { optionLabelText } from './schema'
import type { JsonValue, ModOption, ModOptionChoice, SaveMod } from './api/types'

export type NormalizedOption = ModOption & {
  key: string
  kind: 'number' | 'string' | 'boolean' | 'select' | 'multi'
  choices: Array<{ value: string; label: string }>
  /** `label` 为空的作者占位项：渲染成标题分割线，不参与提交。 */
  divider: boolean
  title: string
}

function normalizeType(option: ModOption): NormalizedOption['kind'] {
  const declared = option.type?.toLowerCase()
  if (declared === 'bool' || declared === 'boolean') return 'boolean'
  if (declared === 'number' || declared === 'int' || declared === 'float') return 'number'
  if (declared === 'select' || declared === 'enum') return 'select'
  if (declared === 'multi' || declared === 'multiselect') return 'multi'
  if (declared === 'string') return 'string'
  if ((option.options?.length ?? 0) > 0) return 'select'
  if (typeof option.default === 'boolean') return 'boolean'
  if (typeof option.default === 'number') return 'number'
  return 'string'
}

function normalizeChoices(choices: ModOptionChoice[] | undefined) {
  return (choices ?? []).map((choice) => {
    if (choice !== null && typeof choice === 'object') {
      return {
        value: String(choice.value ?? choice.data ?? ''),
        label: optionLabelText(choice),
      }
    }
    return { value: String(choice), label: optionLabelText(choice) }
  })
}

export function normalizeModOptions(mod: SaveMod): NormalizedOption[] {
  const raw = mod.options
  if (!raw) return []
  const entries: ModOption[] = Array.isArray(raw)
    ? raw
    : Object.entries(raw).map(([key, option]) => ({ ...option, key }))
  return entries.flatMap((option, index) => {
    const name =
      typeof option.name === 'string'
        ? option.name
        : typeof option.key === 'string'
          ? option.key
          : ''
    const label = typeof option.label === 'string' ? option.label : ''
    if (label.trim() === '' && name.trim() === '') return []
    const divider = label.trim() === ''
    return [
      {
        ...option,
        key: divider
          ? `__divider_${index}_${name}`
          : String(option.key ?? option.name ?? `option_${index}`),
        kind: normalizeType(option),
        choices: normalizeChoices(option.options),
        divider,
        title: name,
      },
    ]
  })
}

export function modOptionValues(mod: SaveMod): Record<string, JsonValue> {
  const values = { ...(mod.values ?? mod.configuration_options ?? {}) }
  for (const option of normalizeModOptions(mod)) {
    if (option.divider) continue
    if (!Object.prototype.hasOwnProperty.call(values, option.key) && option.default !== undefined) {
      values[option.key] = option.default
    }
  }
  return values
}

export function submitValues(
  options: NormalizedOption[],
  values: Record<string, JsonValue>,
): Record<string, JsonValue> {
  const result: Record<string, JsonValue> = {}
  for (const option of options) {
    if (option.divider) continue
    if (Object.prototype.hasOwnProperty.call(values, option.key)) {
      result[option.key] = values[option.key]
    }
  }
  return result
}

export function buildSaveModBody(
  options: NormalizedOption[],
  values: Record<string, JsonValue>,
  enabled: boolean,
): { enabled: boolean; options?: Record<string, JsonValue> } {
  if (!options.some((option) => !option.divider)) {
    return { enabled }
  }
  return { enabled, options: submitValues(options, values) }
}
