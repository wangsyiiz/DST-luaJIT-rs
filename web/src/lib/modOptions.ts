import { optionLabelText } from './schema'
import type { JsonValue, ModOption, ModOptionChoice, SaveMod } from './api/types'

export type NormalizedOption = ModOption & {
  key: string
  kind: 'number' | 'string' | 'boolean' | 'select' | 'multi'
  choices: Array<{ value: string; label: string }>
  /** 分组标题/占位项：渲染成（可带标题的）分隔线，不参与提交。 */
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

/** 作者用单条空选项 + 空默认值做的分组/留白占位。 */
function isEmptyPlaceholder(option: ModOption): boolean {
  const choices = option.options
  if (!Array.isArray(choices) || choices.length !== 1) return false
  const only = choices[0]
  if (only === null || typeof only !== 'object') return false
  return only.description === '' && only.data === '' && option.default === ''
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
    const title = label.trim()
    // 判定顺序：name=="Title" → 单条空选项占位 → 其它空条目 → 普通字段。
    // Title 条目无论 label 是否为空都是分隔线（空 label 渲染无文字分隔线）；
    // 通用占位项有 label 才当标题，无 label 直接跳过。
    const isTitle = name.trim() === 'Title'
    const divider = isTitle || isEmptyPlaceholder(option)
    if (!divider && label.trim() === '' && name.trim() === '') return []
    if (divider && !isTitle && title === '') return []
    return [
      {
        ...option,
        key: divider
          ? `__divider_${index}_${title || name}`
          : String(option.key ?? option.name ?? `option_${index}`),
        kind: normalizeType(option),
        choices: normalizeChoices(option.options),
        divider,
        title: divider ? title : name,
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
