import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from '../../lib/api/endpoints'
import { describeError } from '../../lib/api/client'
import type {
  JsonValue,
  ModUpdateInfo,
  ModQueueAction,
  ModQueueResponse,
  ModUpdatesResponse,
  SaveMod,
  SaveModsResponse,
} from '../../lib/api/types'
import { Badge } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { CardHeader } from '../../components/ui/Card'
import { TextInput, Toggle } from '../../components/ui/Field'
import { Dialog } from '../../components/ui/Dialog'
import { EmptyState, ErrorState, LoadingBlock } from '../../components/ui/State'
import { toast } from '../../components/ui/toast'
import {
  ChevronDownIcon,
  DownloadIcon,
  PuzzleIcon,
  SearchIcon,
  SettingsIcon,
  XIcon,
} from '../../components/icons'
import {
  queueEntryFor,
  useModQueue,
  withOptimisticEnqueue,
  type ModQueueEntry,
} from '../../lib/useModQueue'
import {
  buildSaveModBody,
  filterModOptions,
  modOptionValues,
  normalizeModOptions,
} from '../../lib/modOptions'
import { ModOptionsList } from './ModOptionsList'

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

/** 存档 modoverrides 用 `workshop-<id>`，mod-updates 返回归一化后的数字 id。 */
function normalizeModId(id: string): string {
  return id.startsWith('workshop-') ? id.slice('workshop-'.length) : id
}

export function SaveModsPanel({ cluster }: { cluster: string }) {
  const queryClient = useQueryClient()
  const queue = useModQueue()
  const [menuOpen, setMenuOpen] = useState(false)
  const [openFocus, setOpenFocus] = useState<'first' | 'last'>('first')
  const menuRef = useRef<HTMLDivElement | null>(null)
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([])
  const mods = useQuery({
    queryKey: ['save-mods', cluster],
    queryFn: ({ signal }) => api.saveMods(cluster, signal),
  })
  const updates = useQuery({
    queryKey: ['save-mod-updates', cluster],
    queryFn: ({ signal }) => api.saveModUpdates(cluster, false, signal),
  })
  const list = normalizeMods(mods.data)
  const updatesById = useMemo(() => {
    const map = new Map<string, ModUpdateInfo>()
    for (const item of updates.data?.mods ?? []) {
      map.set(normalizeModId(item.id), item)
    }
    return map
  }, [updates.data])
  const downloadIds = list.filter((mod) => mod.installed === false).map((mod) => mod.id)
  const detectingUpdates = updates.isPending || updates.isFetching
  const updatesKnown = !updates.isError && !updates.isPending
  const installedIds = list.filter((mod) => mod.installed !== false).map((mod) => mod.id)
  const updateIds = updates.isError
    ? installedIds
    : installedIds.filter(
        (id) => updatesById.get(normalizeModId(id))?.update_available === true,
      )
  const inconsistent = mods.data?.inconsistent === true
  const enqueue = useMutation({
    mutationFn: ({ action, ids }: { action: ModQueueAction; ids: string[] }) =>
      api.enqueueMods({ action, ids }),
    onSuccess: (response, { action, ids }) => {
      setMenuOpen(false)
      toast.success(
        action === 'download'
          ? `已开始下载 ${response.queued} 个模组`
          : `已开始更新 ${response.queued} 个模组`,
      )
      queryClient.setQueryData<ModQueueResponse>(['mod-queue'], (old) =>
        withOptimisticEnqueue(old, action, ids, response.queued),
      )
      void queryClient.invalidateQueries({ queryKey: ['mod-queue'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })
  const queueActiveAction: ModQueueAction | null =
    (enqueue.isPending && enqueue.variables ? enqueue.variables.action : null) ??
    (queue.data?.running?.action === 'download' ||
    queue.data?.pending.some((task) => task.action === 'download')
      ? 'download'
      : queue.data?.running?.action === 'update' ||
          queue.data?.pending.some((task) => task.action === 'update')
        ? 'update'
        : null)

  useEffect(() => {
    if (!menuOpen) return undefined
    const items = itemRefs.current.filter((item): item is HTMLButtonElement => item !== null)
    const target = openFocus === 'last' ? items[items.length - 1] : items[0]
    target?.focus()
    function onPointerDown(event: PointerEvent) {
      if (!menuRef.current?.contains(event.target as Node)) setMenuOpen(false)
    }
    document.addEventListener('pointerdown', onPointerDown)
    return () => document.removeEventListener('pointerdown', onPointerDown)
  }, [menuOpen, openFocus])

  function handleMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Escape') {
      event.preventDefault()
      setMenuOpen(false)
      triggerRef.current?.focus()
      return
    }
    if (event.key === 'Tab') {
      setMenuOpen(false)
      return
    }
    const items = itemRefs.current.filter((item): item is HTMLButtonElement => item !== null)
    if (items.length === 0) return
    const current = items.indexOf(document.activeElement as HTMLButtonElement)
    let next = current
    if (event.key === 'ArrowDown') next = (current + 1) % items.length
    else if (event.key === 'ArrowUp') next = (current - 1 + items.length) % items.length
    else if (event.key === 'Home') next = 0
    else if (event.key === 'End') next = items.length - 1
    else return
    event.preventDefault()
    items[next]?.focus()
  }

  async function refresh() {
    await queryClient.invalidateQueries({ queryKey: ['save-mods', cluster] })
    await queryClient.invalidateQueries({ queryKey: ['mods'] })
    await queryClient.invalidateQueries({ queryKey: ['save-mod-updates', cluster] })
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
        aside={
          <>
            <Badge tone="neutral">{list.length} 个</Badge>
            <div ref={menuRef} className="relative">
              <Button
                ref={triggerRef}
                size="sm"
                variant="secondary"
                icon={<DownloadIcon size={13} />}
                loading={queueActiveAction !== null}
                aria-haspopup="menu"
                aria-expanded={menuOpen}
                onClick={() => {
                  setOpenFocus('first')
                  setMenuOpen((open) => !open)
                }}
                onKeyDown={(event) => {
                  if (event.key === 'ArrowDown' || event.key === 'Enter' || event.key === ' ') {
                    event.preventDefault()
                    setOpenFocus('first')
                    setMenuOpen(true)
                  } else if (event.key === 'ArrowUp') {
                    event.preventDefault()
                    setOpenFocus('last')
                    setMenuOpen(true)
                  } else if (event.key === 'Escape') {
                    setMenuOpen(false)
                  }
                }}
              >
                {queueActiveAction === 'download'
                  ? '下载中'
                  : queueActiveAction === 'update'
                    ? '更新中'
                    : '批量操作'}
                {queueActiveAction === null ? (
                  <ChevronDownIcon size={12} className="text-faint" />
                ) : null}
              </Button>
              {menuOpen ? (
                <div
                  role="menu"
                  className="overlay-glass absolute top-full right-0 z-20 mt-1 w-36 overflow-hidden rounded-lg p-1"
                  onKeyDown={handleMenuKeyDown}
                >
                  <button
                    ref={(node) => {
                      itemRefs.current[0] = node
                    }}
                    type="button"
                    role="menuitem"
                    disabled={queueActiveAction !== null || downloadIds.length === 0}
                    className="block w-full rounded-md px-3 py-1.5 text-left text-sm text-ink transition-colors hover:enabled:bg-hover disabled:cursor-not-allowed disabled:opacity-50"
                    onClick={() => {
                      if (queueActiveAction !== null || downloadIds.length === 0) return
                      enqueue.mutate({ action: 'download', ids: downloadIds })
                    }}
                  >
                    下载全部
                  </button>
                  <button
                    ref={(node) => {
                      itemRefs.current[1] = node
                    }}
                    type="button"
                    role="menuitem"
                    disabled={
                      queueActiveAction !== null ||
                      detectingUpdates ||
                      updateIds.length === 0
                    }
                    className="block w-full rounded-md px-3 py-1.5 text-left text-sm text-ink transition-colors hover:enabled:bg-hover disabled:cursor-not-allowed disabled:opacity-50"
                    onClick={() => {
                      if (
                        queueActiveAction !== null ||
                        detectingUpdates ||
                        updateIds.length === 0
                      )
                        return
                      enqueue.mutate({ action: 'update', ids: updateIds })
                    }}
                  >
                    更新全部
                  </button>
                </div>
              ) : null}
            </div>
          </>
        }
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
                queueEntry={queueEntryFor(queue.data, mod.id)}
                updateInfo={
                  updatesKnown ? updatesById.get(normalizeModId(mod.id)) : undefined
                }
                detectingUpdates={detectingUpdates}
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
  queueEntry,
  updateInfo,
  detectingUpdates,
  onSaved,
}: {
  cluster: string
  mod: SaveMod
  queueEntry: ModQueueEntry | null
  updateInfo: ModUpdateInfo | undefined
  detectingUpdates: boolean
  onSaved: () => void
}) {
  const queryClient = useQueryClient()
  const installed = mod.installed !== false
  const options = useMemo(() => normalizeModOptions(mod), [mod])
  const [enabled, setEnabled] = useState(mod.enabled)
  const [values, setValues] = useState<Record<string, JsonValue>>(() => modOptionValues(mod))
  const [dialogOpen, setDialogOpen] = useState(false)
  const [dialogError, setDialogError] = useState<string | null>(null)
  const [search, setSearch] = useState('')
  const visibleOptions = useMemo(() => filterModOptions(options, search), [options, search])
  const name = installed ? mod.name || mod.id : mod.id

  function closeDialog() {
    setDialogOpen(false)
    setSearch('')
  }

  function writeErrorText(response: { errors?: Array<{ shard: string; error: string }> }) {
    return (
      response.errors?.map((item) => `${item.shard}: ${item.error}`).join('；') ||
      '部分 shard 写入失败'
    )
  }

  const save = useMutation({
    mutationFn: () => api.putSaveMod(cluster, mod.id, buildSaveModBody(options, values, enabled)),
    onSuccess: (response) => {
      if (response.ok === false) {
        const text = writeErrorText(response)
        setDialogError(text)
        toast.error(text)
        return
      }
      setDialogError(null)
      closeDialog()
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
    mutationFn: () => api.enqueueMods({ action: 'download', ids: [mod.id] }),
    onSuccess: (response) => {
      queryClient.setQueryData<ModQueueResponse>(['mod-queue'], (old) =>
        withOptimisticEnqueue(old, 'download', [mod.id], response.queued),
      )
      void queryClient.invalidateQueries({ queryKey: ['mod-queue'] })
    },
    onError: (downloadError) => toast.error(describeError(downloadError)),
  })

  const update = useMutation({
    mutationFn: () => api.enqueueMods({ action: 'update', ids: [mod.id] }),
    onSuccess: (response) => {
      queryClient.setQueryData<ModQueueResponse>(['mod-queue'], (old) =>
        withOptimisticEnqueue(old, 'update', [mod.id], response.queued),
      )
      void queryClient.invalidateQueries({ queryKey: ['mod-queue'] })
    },
    onError: (updateError) => toast.error(describeError(updateError)),
  })

  const recheck = useMutation({
    mutationFn: () => api.saveModUpdates(cluster, true),
  })

  const running = queueEntry?.state === 'running'
  const pending = queueEntry?.state === 'pending'
  const percent = running ? queueEntry.percent : null
  const queuedAction = queueEntry?.action
  const noUpdate = updateInfo?.update_available === false
  const progress =
    percent !== null && percent !== undefined
      ? `linear-gradient(to right, color-mix(in srgb, var(--accent) 12%, transparent) ${percent}%, transparent ${percent}%)`
      : undefined
  const actionLabel = (label: string) => {
    if (running) return percent === null ? `${label}…` : `${label} ${Math.round(percent)}%`
    if (pending) return '等待中'
    return label
  }

  async function handleUpdate() {
    if (
      recheck.isPending ||
      detectingUpdates ||
      update.isPending ||
      pending ||
      (running && queuedAction === 'update') ||
      noUpdate
    ) {
      return
    }
    try {
      const data = await recheck.mutateAsync()
      queryClient.setQueryData<ModUpdatesResponse>(['save-mod-updates', cluster], data)
      const latest = data.mods?.find(
        (item) => normalizeModId(item.id) === normalizeModId(mod.id),
      )
      if (latest?.update_available === false) {
        toast.success('已是最新')
        return
      }
    } catch {
      // 重检失败时照常入队更新。
    }
    update.mutate()
  }

  return (
    <div className="relative py-2.5" style={{ background: progress }}>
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
          <>
            <Button
              size="sm"
              variant="secondary"
              icon={<SettingsIcon size={13} />}
              onClick={() => {
                setDialogError(null)
                setSearch('')
                setDialogOpen(true)
              }}
            >
              配置
            </Button>
            <Button
              size="sm"
              variant="secondary"
              icon={<DownloadIcon size={13} />}
              loading={
                recheck.isPending ||
                detectingUpdates ||
                update.isPending ||
                (pending && queuedAction === 'update') ||
                (running && queuedAction === 'update' && percent === null)
              }
              disabled={
                recheck.isPending ||
                detectingUpdates ||
                update.isPending ||
                pending ||
                (running && queuedAction === 'update') ||
                noUpdate
              }
              onClick={() => void handleUpdate()}
            >
              {queuedAction === 'update' ? actionLabel('更新') : '更新'}
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            variant="secondary"
            icon={<DownloadIcon size={13} />}
            loading={
              download.isPending ||
              (pending && queuedAction === 'download') ||
              (running && queuedAction === 'download' && percent === null)
            }
            disabled={
              download.isPending ||
              pending ||
              (running && queuedAction === 'download')
            }
            onClick={() => download.mutate()}
          >
            {queuedAction === 'download' ? actionLabel('下载') : '下载'}
          </Button>
        )}
      </div>

      <Dialog
        open={dialogOpen}
        onClose={closeDialog}
        title={name}
        size="wide"
        toolbar={
          options.length > 0 ? (
            <div className="relative">
              <SearchIcon
                size={14}
                className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint"
              />
              <TextInput
                value={search}
                placeholder="搜索配置项…"
                aria-label="搜索配置项"
                className="pr-8 pl-8"
                onChange={(event) => setSearch(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Escape') setSearch('')
                }}
              />
              {search ? (
                <button
                  type="button"
                  aria-label="清空搜索"
                  title="清空搜索"
                  onClick={() => setSearch('')}
                  className="absolute top-1/2 right-1.5 inline-flex size-6 -translate-y-1/2 items-center justify-center rounded-md text-faint hover:bg-hover/30 hover:text-ink"
                >
                  <XIcon size={13} />
                </button>
              ) : null}
            </div>
          ) : undefined
        }
        footer={
          <>
            <Button
              variant="ghost"
              onClick={closeDialog}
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
          ) : visibleOptions.length === 0 ? (
            <EmptyState icon={<SearchIcon size={32} />} title="没有匹配的配置项" />
          ) : (
            <ModOptionsList
              prefix={mod.id}
              options={visibleOptions}
              values={values}
              disabled={save.isPending}
              onChange={(key, next) =>
                setValues((current) => ({
                  ...current,
                  [key]: next,
                }))
              }
            />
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
