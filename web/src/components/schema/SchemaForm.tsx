import { useId, useState, type ReactNode } from 'react'
import type { FieldSchema, JsonValue, WriteResponse } from '../../lib/api/types'
import {
  coerceInput,
  fieldOptions,
  groupFields,
  isReadonly,
} from '../../lib/schema'
import { cn, formatValue } from '../../lib/format'
import { PlusIcon, TrashIcon } from '../icons'
import { Badge } from '../ui/Badge'
import { Button } from '../ui/Button'
import { Card } from '../ui/Card'
import { Dialog } from '../ui/Dialog'
import { NumberInput, Select, TextInput, Toggle } from '../ui/Field'

export function SchemaForm({
  fields,
  current,
  errors,
  onChange,
  disabled = false,
}: {
  fields: FieldSchema[]
  current: Record<string, JsonValue | undefined>
  errors: Record<string, string>
  onChange: (key: string, value: JsonValue) => void
  disabled?: boolean
}) {
  const prefix = useId().replace(/[:]/g, '')
  const groups = groupFields(fields)

  return (
    <div className="flex flex-col">
      {groups.map((group, index) => (
        <section
          key={group.section}
          className={cn('flex flex-col', index > 0 && 'mt-4 border-t border-line pt-3')}
        >
          <div className="mb-1 flex items-center gap-2">
            <h3 className="text-xs font-semibold tracking-[0.12em] text-faint uppercase">
              [{group.section}]
            </h3>
            <span className="h-px flex-1 bg-line" />
            <span className="text-xs text-faint">{group.fields.length} 项</span>
          </div>
          <div className="divide-y divide-line">
            {group.fields.map((field) => (
              <SchemaField
                key={field.key}
                field={field}
                value={current[field.key]}
                error={errors[field.key]}
                onChange={onChange}
                disabled={disabled}
                id={`${prefix}-${field.key.replace(/[^a-zA-Z0-9_-]/g, '-')}`}
              />
            ))}
          </div>
        </section>
      ))}
    </div>
  )
}

function SchemaField({
  field,
  value,
  error,
  onChange,
  disabled,
  id,
}: {
  field: FieldSchema
  value: JsonValue | undefined
  error?: string
  onChange: (key: string, value: JsonValue) => void
  disabled: boolean
  id: string
}) {
  const readonly = isReadonly(field)
  const options = fieldOptions(field)
  const label = [field.label, field.name, field.key].find((text) => text?.trim()) ?? field.key
  const labelNode = (
    <span className="inline-flex flex-wrap items-baseline gap-x-1.5 break-words">
      <span>{label}</span>
      <code className="font-mono text-xs font-normal break-all text-faint">{field.key}</code>
    </span>
  )

  let control: ReactNode
  if (readonly) {
    if (field.type === 'bool') {
      control = (
        <div className="flex h-8 items-center gap-2">
          <Toggle checked={Boolean(value)} onChange={() => undefined} disabled label={label} />
          <span className="text-sm text-faint">{value ? '开' : '关'}（只读）</span>
        </div>
      )
    } else if (field.type === 'map') {
      control = (
        <pre className="scroll-slim max-h-32 w-full overflow-auto rounded-lg border border-line bg-transparent px-2.5 py-2 font-mono text-xs text-faint">
          {JSON.stringify(value ?? {}, null, 2)}
        </pre>
      )
    } else {
      control = (
        <TextInput
          id={id}
          disabled
          value={value === null || value === undefined ? '' : String(value)}
        />
      )
    }
  } else if (field.type === 'bool') {
    control = (
      <div className="flex h-8 items-center gap-2">
        <Toggle
          id={id}
          checked={Boolean(value)}
          onChange={(next) => onChange(field.key, next)}
          disabled={disabled}
          label={label}
        />
        <span className="text-sm text-muted">{value ? '开' : '关'}</span>
      </div>
    )
  } else if (field.type === 'enum') {
    control = (
      <Select
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        onChange={(event) => onChange(field.key, event.target.value)}
        disabled={disabled}
      >
        <option value="">请选择</option>
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </Select>
    )
  } else if (field.type === 'int' || field.type === 'float') {
    control = (
      <NumberInput
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        min={field.range?.min}
        max={field.range?.max}
        step={field.type === 'int' ? 1 : 'any'}
        onChange={(event) => onChange(field.key, coerceInput(field, event.target.value))}
        disabled={disabled}
        placeholder={field.range ? `${field.range.min}–${field.range.max}` : undefined}
      />
    )
  } else if (field.type === 'map') {
    control = (
      <KeyValueEditor
        value={value}
        onChange={(next) => onChange(field.key, next)}
        disabled={disabled}
      />
    )
  } else {
    control = (
      <TextInput
        id={id}
        value={value === null || value === undefined ? '' : String(value)}
        onChange={(event) => onChange(field.key, event.target.value)}
        disabled={disabled}
        placeholder={field.path ? '/path/to/...' : undefined}
        className={field.path ? 'font-mono text-sm' : undefined}
      />
    )
  }

  return (
    <div className="flex flex-col gap-1.5 py-2.5 sm:flex-row sm:items-center sm:gap-4">
      <div className="min-w-0 sm:w-[45%] sm:shrink-0">
        <div className="flex flex-wrap items-center gap-1.5">
          <label htmlFor={id} className="text-sm font-medium text-ink">
            {labelNode}
          </label>
          {readonly ? (
            <span className="rounded border border-line px-1 py-px text-xs text-faint">只读</span>
          ) : null}
          {field.danger ? (
            <span className="rounded border border-danger/30 bg-danger/10 px-1 py-px text-xs text-danger-text">
              危险
            </span>
          ) : null}
        </div>
        {field.help ? <p className="mt-0.5 text-xs text-faint">{field.help}</p> : null}
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex w-full min-w-0 items-center justify-end">{control}</div>
        {error ? (
          <p className="mt-1 flex items-center gap-1 text-sm text-danger-text" role="alert">
            {error}
          </p>
        ) : null}
      </div>
    </div>
  )
}

type Row = { id: number; key: string; value: string }

let rowSeq = 1

export function KeyValueEditor({
  value,
  onChange,
  disabled = false,
}: {
  value: JsonValue | undefined
  onChange: (next: Record<string, string>) => void
  disabled?: boolean
}) {
  const [rows, setRows] = useState<Row[]>(() => {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return []
    return Object.entries(value as Record<string, JsonValue>).map(([key, item]) => ({
      id: rowSeq++,
      key,
      value: String(item ?? ''),
    }))
  })

  function emit(next: Row[]) {
    setRows(next)
    const object: Record<string, string> = {}
    for (const row of next) {
      const key = row.key.trim()
      if (key) object[key] = row.value
    }
    onChange(object)
  }

  return (
    <div className="grid w-full gap-1.5">
      {rows.length === 0 ? (
        <p className="rounded-lg border border-dashed border-line px-2.5 py-2 text-sm text-faint">
          还没有键值对。
        </p>
      ) : null}
      {rows.map((row, index) => (
        <div key={row.id} className="flex items-center gap-1.5">
          <TextInput
            value={row.key}
            aria-label={`第 ${index + 1} 行键名`}
            placeholder="原文件名"
            disabled={disabled}
            className="flex-1 font-mono text-sm"
            onChange={(event) =>
              emit(rows.map((item) => (item.id === row.id ? { ...item, key: event.target.value } : item)))
            }
          />
          <span className="text-faint">→</span>
          <TextInput
            value={row.value}
            aria-label={`第 ${index + 1} 行值`}
            placeholder="新文件名"
            disabled={disabled}
            className="flex-1 font-mono text-sm"
            onChange={(event) =>
              emit(rows.map((item) => (item.id === row.id ? { ...item, value: event.target.value } : item)))
            }
          />
          <Button
            size="sm"
            variant="ghost"
            aria-label="删除这一行"
            disabled={disabled}
            onClick={() => emit(rows.filter((item) => item.id !== row.id))}
            icon={<TrashIcon size={13} />}
          />
        </div>
      ))}
      <div>
        <Button
          size="sm"
          variant="ghost"
          icon={<PlusIcon size={13} />}
          disabled={disabled}
          onClick={() => emit([...rows, { id: rowSeq++, key: '', value: '' }])}
        >
          添加一行
        </Button>
      </div>
    </div>
  )
}

export function WriteResultPanel({ result }: { result: WriteResponse }) {
  const written = result.written ?? []
  const backups = result.backups ?? []
  return (
    <Card padded radius={8} className="!rounded-lg !px-3 !py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <Badge tone="success">已保存</Badge>
        {result.restart_required ? (
          <Badge tone="warn">重启后生效</Badge>
        ) : null}
        <span className="text-sm text-faint">
          写入 {written.length} 项
          {written.length > 0 ? `：${written.join(', ')}` : ''}
        </span>
      </div>
      {result.restart_required ? (
        <p className="mt-1 text-sm text-warn-text">改动含 restart 字段：需要先停止再启动实例才会生效。</p>
      ) : null}
      <p className="mt-1 text-xs break-all text-faint">
        备份：<code className="font-mono">{result.backup ?? '（文件此前不存在，无备份）'}</code>
      </p>
      {backups.length > 1 ? (
        <details className="mt-1 text-xs text-faint">
          <summary className="cursor-pointer">全部备份（{backups.length}）</summary>
          <ul className="mt-1 grid gap-0.5 font-mono">
            {backups.map((path) => (
              <li key={path} className="break-all">
                {path}
              </li>
            ))}
          </ul>
        </details>
      ) : null}
    </Card>
  )
}

export function DangerConfirmDialog({
  open,
  fields,
  current,
  valuesForSubmit,
  pending,
  onClose,
  onConfirm,
}: {
  open: boolean
  fields: FieldSchema[]
  current: Record<string, JsonValue | undefined>
  valuesForSubmit: Record<string, JsonValue>
  pending: boolean
  onClose: () => void
  onConfirm: () => void
}) {
  return (
    <Dialog
      open={open}
      onClose={onClose}
      title="确认危险改动"
      description="这些字段被标记为 danger；后端要求提交时带 confirm=true。"
      footer={
        <>
          <Button variant="ghost" onClick={onClose} disabled={pending}>
            取消
          </Button>
          <Button variant="danger" onClick={onConfirm} loading={pending}>
            确认写入
          </Button>
        </>
      }
    >
      <ul className="grid gap-2">
        {fields.map((field) => (
          <li key={field.key} className="rounded-lg border border-line bg-transparent px-3 py-2">
            <p className="text-sm font-medium text-ink">{field.label || field.key}</p>
            <p className="mt-1 text-sm text-muted">
              <span className="font-mono text-faint">{formatValue(current[field.key])}</span>
              <span className="mx-2 text-faint">→</span>
              <span className="font-mono text-ink">{formatValue(valuesForSubmit[field.key])}</span>
            </p>
          </li>
        ))}
      </ul>
    </Dialog>
  )
}
