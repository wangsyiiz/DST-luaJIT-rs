import { useMemo, useState } from 'react'
import type { FieldSchema, JsonValue } from './api/types'
import { deepEqual, isReadonly, normalizeValue, validateAll } from './schema'

export type SchemaDraft = {
  current: Record<string, JsonValue | undefined>
  errors: Record<string, string>
  changes: FieldSchema[]
  valuesForSubmit: Record<string, JsonValue>
  dangerFields: FieldSchema[]
  setValue: (key: string, value: JsonValue) => void
  reset: () => void
}

/**
 * 稀疏覆盖：只有用户改过的键进 overrides，服务端值刷新时不会覆盖用户输入。
 * 提交时把当前值和原始值对比，只发送真正改过的键。
 */
export function useSchemaDraft(
  fields: FieldSchema[],
  values: Record<string, JsonValue>,
): SchemaDraft {
  const [overrides, setOverrides] = useState<Record<string, JsonValue>>({})

  const current = useMemo(() => {
    const result: Record<string, JsonValue | undefined> = {}
    for (const field of fields) {
      result[field.key] = Object.prototype.hasOwnProperty.call(overrides, field.key)
        ? overrides[field.key]
        : values[field.key]
    }
    return result
  }, [fields, values, overrides])

  const errors = useMemo(() => validateAll(fields, current), [fields, current])

  const changes = useMemo(
    () =>
      fields.filter(
        (field) =>
          !isReadonly(field) &&
          Object.prototype.hasOwnProperty.call(overrides, field.key) &&
          !deepEqual(overrides[field.key], values[field.key]),
      ),
    [fields, values, overrides],
  )

  const valuesForSubmit = useMemo(() => {
    const result: Record<string, JsonValue> = {}
    for (const field of changes) {
      result[field.key] = normalizeValue(field, current[field.key])
    }
    return result
  }, [changes, current])

  return {
    current,
    errors,
    changes,
    valuesForSubmit,
    dangerFields: changes.filter((field) => field.danger),
    setValue: (key, value) => setOverrides((prev) => ({ ...prev, [key]: value })),
    reset: () => setOverrides({}),
  }
}
