import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../../lib/api/endpoints'
import { describeError } from '../../lib/api/client'
import { downloadMod } from '../../lib/modDownloads'
import { optionLabelText } from '../../lib/schema'
import type {
  JsonValue,
  ModOption,
  ModOptionChoice,
  SaveMod,
  SaveModsResponse,
} from '../../lib/api/types'
import { Badge } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { CardHeader } from '../../components/ui/Card'
import { Checkbox, NumberInput, Select, TextInput, Toggle } from '../../components/ui/Field'
import { Dialog } from '../../components/ui/Dialog'
import { EmptyState, ErrorState, LoadingBlock } from '../../components/ui/State'
import { toast } from '../../components/ui/toast'
import { DownloadIcon, PuzzleIcon, SettingsIcon } from '../../components/icons'

type NormalizedOption = ModOption & {
  key: string
  kind: 'number' | 'string' | 'boolean' | 'select' | 'multi'
  choices: Array<{ value: string; label: string }>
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

function normalizeOptions(mod: SaveMod): NormalizedOption[] {
  const raw = mod.options
  if (!raw) return []
  const entries: ModOption[] = Array.isArray(raw)
    ? raw
    : Object.entries(raw).map(([key, option]) => ({ ...option, key }))
  return entries.map((option, index) => ({
    ...option,
    key: String(option.key ?? option.name ?? `option_${index}`),
    kind: normalizeType(option),
    choices: normalizeChoices(option.options),
  }))
}

function modValues(mod: SaveMod): Record<string, JsonValue> {
  const values = { ...(mod.values ?? mod.configuration_options ?? {}) }
  for (const option of normalizeOptions(mod)) {
    if (!Object.prototype.hasOwnProperty.call(values, option.key) && option.default !== undefined) {
      values[option.key] = option.default
    }
  }
  return values
}

function normalizeMods(data: SaveModsResponse | undefined): SaveMod[] {
  const raw = data?.mods
  if (!raw) return []
  if (Array.isArray(raw)) {
    return raw.map((mod) => ({ ...mod, id: String(mod.id), installed: mod.installed !== false }))
  }
  return Object.entries(raw).map(([id, mod]) => ({
    ...mod,
    id,
    installed: mod.installed !== false,
  }))
}

export function SaveModsPanel({ cluster }: { cluster: string }) {
  const queryClient = useQueryClient()
  const mods = useQuery({
    queryKey: ['save-mods', cluster],
    queryFn: ({ signal }) => api.saveMods(cluster, signal),
  })
  const list = normalizeMods(mods.data)
  const inconsistent = mods.data?.inconsistent === true

  async function refresh() {
    await queryClient.invalidateQueries({ queryKey: ['save-mods', cluster] })
    await queryClient.invalidateQueries({ queryKey: ['mods'] })
  }

  return (
    <div className="flex min-h-0 flex-col">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <PuzzleIcon size={14} className="text-faint" />
            模组
          </span>
        }
        aside={<Badge tone="neutral">{list.length} 个</Badge>}
      />

      {inconsistent ? (
        <div className="shrink-0 border-b border-warn/35 px-3 py-2 text-sm text-warn-text">
          各 shard 模组配置不一致
        </div>
      ) : null}

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-3.5">
        {mods.error ? (
          <ErrorState message={describeError(mods.error)} onRetry={() => void mods.refetch()} />
        ) : mods.isPending ? (
          <LoadingBlock label="读取模组…" />
        ) : list.length === 0 ? (
          <EmptyState icon={<PuzzleIcon size={36} />} title="此存档没有使用模组" />
        ) : (
          <div className="divide-y divide-line">
            {list.map((mod) => (
              <ModRow
                key={`${mod.id}:${mod.installed !== false}`}
                cluster={cluster}
                mod={mod}
                onSaved={() => void refresh()}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  )
}

function ModRow({
  cluster,
  mod,
  onSaved,
}: {
  cluster: string
  mod: SaveMod
  onSaved: () => void
}) {
  const installed = mod.installed !== false
  const options = useMemo(() => normalizeOptions(mod), [mod])
  const [enabled, setEnabled] = useState(mod.enabled)
  const [values, setValues] = useState<Record<string, JsonValue>>(() => modValues(mod))
  const [dialogOpen, setDialogOpen] = useState(false)
  const [dialogError, setDialogError] = useState<string | null>(null)
  const name = installed ? mod.name || mod.id : mod.id

  function writeErrorText(response: { errors?: Array<{ shard: string; error: string }> }) {
    return (
      response.errors?.map((item) => `${item.shard}: ${item.error}`).join('；') ||
      '部分 shard 写入失败'
    )
  }

  const save = useMutation({
    mutationFn: () =>
      api.putSaveMod(
        cluster,
        mod.id,
        options.length > 0 ? { enabled, options: values } : { enabled },
      ),
    onSuccess: (response) => {
      if (response.ok === false) {
        const text = writeErrorText(response)
        setDialogError(text)
        toast.error(text)
        return
      }
      setDialogError(null)
      setDialogOpen(false)
      toast.success(`已保存 ${name}`)
      onSaved()
    },
    onError: (saveError) => {
      const text = describeError(saveError)
      setDialogError(text)
      toast.error(text)
    },
  })

  const toggle = useMutation({
    mutationFn: (next: boolean) => api.putSaveMod(cluster, mod.id, { enabled: next }),
    onSuccess: (response, next) => {
      if (response.ok === false) {
        setEnabled(!next)
        toast.error(writeErrorText(response))
        return
      }
      onSaved()
    },
    onError: (toggleError) => {
      setEnabled(mod.enabled)
      toast.error(describeError(toggleError))
    },
  })

  const download = useMutation({
    mutationFn: () => downloadMod(mod.id, false),
    onSuccess: () => {
      toast.success(`已下载 ${name}`)
      onSaved()
    },
    onError: (downloadError) => toast.error(describeError(downloadError)),
  })

  return (
    <div className="py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <ModIcon url={installed ? `/api/mods/${mod.id}/icon` : null} fallback={name} />
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5">
            <span className="truncate text-sm font-semibold text-ink" title={name}>
              {name}
            </span>
            {installed ? (
              <code className="font-mono text-xs text-faint">{mod.id}</code>
            ) : null}
            <Badge tone={installed ? 'success' : 'neutral'}>
              {installed ? '已下载' : '未下载'}
            </Badge>
          </div>
        </div>
        <Toggle
          checked={enabled}
          onChange={(next) => {
            setEnabled(next)
            toggle.mutate(next)
          }}
          disabled={toggle.isPending}
          label={`${name} enabled`}
        />
        {installed ? (
          <Button
            size="sm"
            variant="secondary"
            icon={<SettingsIcon size={13} />}
            onClick={() => {
              setDialogError(null)
              setDialogOpen(true)
            }}
          >
            配置
          </Button>
        ) : (
          <Button
            size="sm"
            variant="secondary"
            icon={<DownloadIcon size={13} />}
            loading={download.isPending}
            onClick={() => download.mutate()}
          >
            下载
          </Button>
        )}
      </div>

      <Dialog
        open={dialogOpen}
        onClose={() => setDialogOpen(false)}
        title={name}
        footer={
          <>
            <Button
              variant="ghost"
              onClick={() => setDialogOpen(false)}
              disabled={save.isPending}
            >
              取消
            </Button>
            <Button variant="primary" loading={save.isPending} onClick={() => save.mutate()}>
              保存
            </Button>
          </>
        }
      >
        <div className="grid gap-2">
          {dialogError ? (
            <p role="alert" className="text-sm break-words text-danger-text">
              {dialogError}
            </p>
          ) : null}
          {options.length === 0 ? (
            <EmptyState icon={<PuzzleIcon size={32} />} title="无配置项" />
          ) : (
            options.map((option) => (
              <OptionField
                key={option.key}
                prefix={mod.id}
                option={option}
                value={values[option.key]}
                disabled={save.isPending}
                onChange={(next) =>
                  setValues((current) => ({
                    ...current,
                    [option.key]: next,
                  }))
                }
              />
            ))
          )}
        </div>
      </Dialog>
    </div>
  )
}

function ModIcon({ url, fallback }: { url?: string | null; fallback: string }) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null)
  const initial = (fallback.trim().slice(0, 1) || '?').toUpperCase()
  const showImage = Boolean(url) && failedUrl !== url
  return (
    <span className="flex h-8 w-8 shrink-0 items-center justify-center overflow-hidden rounded-md border border-line/60 bg-hover/30 text-xs font-semibold text-faint">
      {showImage ? (
        <img
          src={url ?? undefined}
          alt=""
          className="h-full w-full object-cover"
          onError={() => setFailedUrl(url ?? null)}
        />
      ) : (
        <span aria-hidden="true">{initial}</span>
      )}
    </span>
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
  const label = [option.label, option.name, option.key].find((text) => text?.trim()) ?? option.key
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
