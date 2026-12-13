import type { FieldSchema, JsonValue } from './api/types'

export type Option = { value: string; label: string }
export type FieldGroup = { section: string; fields: FieldSchema[] }

/** 选项没有任何可用文案时的占位符（功能必需，避免出现无字可点的空白行）。 */
export const EMPTY_OPTION_LABEL = '(空)'

function nonEmptyText(value: unknown): string | null {
  if (value === null || value === undefined) return null
  const text = String(value)
  return text.trim() === '' ? null : text
}

/** 选项文案回退链：description → data → String(value) → `(空)`。 */
export function optionLabelText(choice: unknown): string {
  if (choice !== null && typeof choice === 'object') {
    const record = choice as Record<string, unknown>
    const described = nonEmptyText(record.description) ?? nonEmptyText(record.label)
    if (described) return described
    // 有 data 时以 data 原值为准；data 为空说明这个选项本身没有文案。
    if ('data' in record) return nonEmptyText(record.data) ?? EMPTY_OPTION_LABEL
    return nonEmptyText(record.value) ?? EMPTY_OPTION_LABEL
  }
  return nonEmptyText(choice) ?? EMPTY_OPTION_LABEL
}

/** enum 的 options 兼容字符串数组与 {value,label} 对象数组。 */
export function fieldOptions(field: FieldSchema): Option[] {
  return (field.options ?? []).map((option) => {
    if (typeof option === 'object' && option !== null) {
      return { value: String(option.value), label: optionLabelText(option) }
    }
    return { value: String(option), label: optionLabelText(option) }
  })
}

export function groupFields(fields: FieldSchema[]): FieldGroup[] {
  const groups: FieldGroup[] = []
  const index = new Map<string, FieldGroup>()
  for (const field of fields) {
    const section = field.section || 'CONFIG'
    let group = index.get(section)
    if (!group) {
      group = { section, fields: [] }
      index.set(section, group)
      groups.push(group)
    }
    group.fields.push(field)
  }
  return groups
}

export function deepEqual(left: unknown, right: unknown): boolean {
  if (left === right) return true
  if (typeof left !== typeof right) return false
  if (left === null || right === null) return false
  if (Array.isArray(left) || Array.isArray(right)) {
    if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) return false
    return left.every((item, i) => deepEqual(item, right[i]))
  }
  if (typeof left === 'object' && typeof right === 'object') {
    const leftRecord = left as Record<string, unknown>
    const rightRecord = right as Record<string, unknown>
    const leftKeys = Object.keys(leftRecord)
    const rightKeys = Object.keys(rightRecord)
    if (leftKeys.length !== rightKeys.length) return false
    return leftKeys.every((key) => deepEqual(leftRecord[key], rightRecord[key]))
  }
  return false
}

export function valueEquals(left: unknown, right: unknown): boolean {
  return deepEqual(left, right)
}

export function isReadonly(field: FieldSchema): boolean {
  return field.edit === 'readonly'
}

/** 表单校验：返回这一项的错因（null = 通过）。 */
export function validateField(field: FieldSchema, value: unknown): string | null {
  if (isReadonly(field)) return null

  if (field.type === 'int' || field.type === 'float') {
    if (value === '' || value === null || value === undefined) {
      return field.key === 'max_players' ? '最大玩家数不能为空，且至少为 1' : '不能为空'
    }
    const number = typeof value === 'number' ? value : Number(value)
    if (!Number.isFinite(number)) return '请输入有效数字'
    if (field.type === 'int' && !Number.isInteger(number)) return '必须是整数'
    const min = field.range?.min
    const max = field.range?.max
    if (min !== undefined && number < min) return `不能小于 ${min}`
    if (max !== undefined && number > max) return `不能大于 ${max}`
    // 后端 17c 的 max_players 范围是 1–64；即使 schema 漏了 range 也要在前端拦住 0。
    if (field.key === 'max_players' && number < 1) return '最大玩家数至少为 1'
    return null
  }

  if (field.type === 'enum') {
    const options = fieldOptions(field)
    if (options.length === 0) return null
    const text = String(value ?? '')
    if (!options.some((option) => option.value === text)) return '请选择一个有效选项'
    return null
  }

  if (field.type === 'bool') {
    return typeof value === 'boolean' ? null : '请选择开或关'
  }

  if (field.type === 'map') {
    if (value === null || value === undefined) return null
    if (typeof value !== 'object' || Array.isArray(value)) return '必须是键值表'
    const entries = Object.entries(value as Record<string, unknown>)
    for (const [key, item] of entries) {
      if (!key.trim()) return '键名不能为空'
      if (typeof item !== 'string') return `“${key}”的值必须是字符串`
    }
    return null
  }

  return null
}

export function validateAll(fields: FieldSchema[], values: Record<string, unknown>): Record<string, string> {
  const errors: Record<string, string> = {}
  for (const field of fields) {
    const error = validateField(field, values[field.key])
    if (error) errors[field.key] = error
  }
  return errors
}

/** 把输入控件的原始字符串转成提交值。 */
export function coerceInput(field: FieldSchema, raw: string): JsonValue {
  if (field.type === 'int' || field.type === 'float') {
    if (raw.trim() === '') return ''
    const number = Number(raw)
    return Number.isFinite(number) ? number : raw
  }
  return raw
}

/** 提交时按 schema 归一化，避免把 number 写成 string。 */
export function normalizeValue(field: FieldSchema, value: unknown): JsonValue {
  switch (field.type) {
    case 'bool':
      return Boolean(value)
    case 'int':
    case 'float': {
      if (value === '' || value === null || value === undefined) return null
      const number = Number(value)
      return Number.isFinite(number) ? number : null
    }
    case 'enum':
    case 'string':
      return value === null || value === undefined ? '' : String(value)
    case 'map': {
      if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
      const result: Record<string, JsonValue> = {}
      for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
        if (key.trim()) result[key.trim()] = String(item)
      }
      return result
    }
    default:
      return value as JsonValue
  }
}

export function fieldKeyLabel(field: FieldSchema): string {
  return field.label && field.label !== field.key ? `${field.label}（${field.key}）` : field.key
}
