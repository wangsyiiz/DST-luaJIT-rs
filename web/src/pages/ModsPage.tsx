import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTheme } from '../app/theme-context'
import { useEffects } from '../app/effects'
import { useMediaQuery } from '../lib/useMediaQuery'
import {
  DownloadIcon,
  PuzzleIcon,
  RefreshIcon,
  SearchIcon,
  TrashIcon,
  XIcon,
} from '../components/icons'
import { Badge } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { Checkbox, Field, TextInput } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { EmptyState, ErrorState, SkeletonRows } from '../components/ui/State'
import { Spinner } from '../components/ui/Spinner'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { toast } from '../components/ui/toast'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type { ModQueueResponse, ModRecord } from '../lib/api/types'
import { downloadMod } from '../lib/modDownloads'
import { queueEntryFor, useModQueue, withOptimisticEnqueue } from '../lib/useModQueue'
import { useDebouncedValue } from '../lib/useDebouncedValue'
import { cn, formatKB } from '../lib/format'
import SwipeRow from '../components/rb/SwipeRow/SwipeRow'

export function ModsPage() {
  const queryClient = useQueryClient()
  const theme = useTheme()
  const effects = useEffects()
  const desktop = useMediaQuery('(min-width: 901px)')
  const mods = useQuery({
    queryKey: ['mods'],
    queryFn: ({ signal }) => api.mods(signal),
    refetchInterval: 10_000,
  })
  const [modid, setModid] = useState('')
  const [search, setSearch] = useState('')
  const [addError, setAddError] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<ModRecord | null>(null)
  const [purge, setPurge] = useState(false)
  const [deleteError, setDeleteError] = useState<string | null>(null)
  const modsRefreshRef = useRef(false)
  const [modsRefreshing, setModsRefreshing] = useState(false)
  const queue = useModQueue()

  async function requestModsRefresh() {
    if (modsRefreshRef.current) return
    modsRefreshRef.current = true
    setModsRefreshing(true)
    try {
      await mods.refetch()
    } catch {
      // 查询错误由 ToastOnChange 呈现。
    } finally {
      modsRefreshRef.current = false
      setModsRefreshing(false)
    }
  }

  const accent = theme.mode === 'dark' ? '#dedede' : '#171717'
  const debouncedSearch = useDebouncedValue(search, 250).trim().toLowerCase()
  const list = (mods.data?.mods ?? []).filter(
    (mod) =>
      !debouncedSearch ||
      mod.id.toLowerCase().includes(debouncedSearch) ||
      mod.name.toLowerCase().includes(debouncedSearch),
  )

  const add = useMutation({
    mutationFn: async () => {
      const id = extractModId(modid)
      if (!id) throw new Error('modid 必须是数字或包含数字的创意工坊 URL')
      return downloadMod(id)
    },
    onSuccess: async (job) => {
      setAddError(null)
      setModid('')
      toast.success(`已下载 ${job.id}`)
      await queryClient.invalidateQueries({ queryKey: ['mods'] })
    },
    onError: (error) => setAddError(describeError(error)),
  })

  const remove = useMutation({
    mutationFn: (mod: ModRecord) => api.deleteMod(mod.id, purge, 'all'),
    onSuccess: async (result) => {
      toast.success(
        `已删除 ${result.id}${result.removed ? '' : '（目录不存在，仅移除登记）'}${
          result.purged.length > 0 ? `，清理 override：${result.purged.join(', ')}` : ''
        }`,
      )
      setDeleting(null)
      setPurge(false)
      await queryClient.invalidateQueries({ queryKey: ['mods'] })
    },
    onError: (error) => setDeleteError(describeError(error)),
  })

  const enqueue = useMutation({
    mutationFn: (body: Parameters<typeof api.enqueueMods>[0]) => api.enqueueMods(body),
    onSuccess: (response, body) => {
      if ('ids' in body) {
        queryClient.setQueryData<ModQueueResponse>(['mod-queue'], (old) =>
          withOptimisticEnqueue(old, body.action, body.ids, response.queued),
        )
      }
      void queryClient.invalidateQueries({ queryKey: ['mod-queue'] })
    },
    onError: (error) => toast.error(`操作失败：${describeError(error)}`),
  })

  function isDownloadInFlight(id: string) {
    if (!enqueue.isPending || !enqueue.variables) return false
    return 'ids' in enqueue.variables && enqueue.variables.ids.includes(id)
  }

  function submitAdd() {
    setAddError(null)
    if (!extractModId(modid)) {
      setAddError('modid 必须是数字或包含数字的创意工坊 URL')
      return
    }
    add.mutate()
  }

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Mods"
        title="模组"
        description="mods/ 目录、dedicated_server_mods_setup.lua 与各 shard 的 modoverrides.lua。"
        actions={
          <IconButton
            label="刷新模组列表"
            onClick={() => void requestModsRefresh()}
            disabled={modsRefreshing}
          >
            {modsRefreshing ? <Spinner size={14} /> : <RefreshIcon size={14} />}
          </IconButton>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-6xl flex-col gap-3">
          <ToastOnChange
            message={mods.error ? describeError(mods.error) : null}
            onceKey="mods"
          />
          <Card enterIndex={0} className="overflow-hidden">
            <CardHeader title="新增模组" />
            <div className="grid gap-3 p-3.5">
              <Field
                label="modid / 创意工坊 URL"
                error={addError}
                hint="例如 378160973 或 https://steamcommunity.com/sharedfiles/filedetails/?id=378160973"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <TextInput
                    value={modid}
                    placeholder="378160973"
                    className="min-w-[220px] flex-1"
                    onChange={(event) => {
                      setModid(event.target.value)
                      setAddError(null)
                    }}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') submitAdd()
                    }}
                  />
                  <Button
                    variant="primary"
                    loading={add.isPending}
                    onClick={submitAdd}
                    disabled={modid.trim() === ''}
                  >
                    添加
                  </Button>
                </div>
              </Field>
            </div>
          </Card>

          <Card enterIndex={1} className="overflow-hidden">
            <CardHeader
              title="模组列表"
              subtitle="id / 名字 / 大小 / 已下载"
              aside={<Badge tone="neutral">{list.length} 个</Badge>}
            />
            <div className="shrink-0 border-b border-line p-2">
              <div className="relative">
                <SearchIcon
                  size={14}
                  className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint"
                />
                <TextInput
                  value={search}
                  placeholder="搜索模组…"
                  aria-label="搜索模组"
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
            </div>
            <div aria-live="polite" aria-busy={modsRefreshing}>
            {modsRefreshing ? (
              <div
                key="mods-refresh-loading"
                data-mods-refresh-loading="1"
                className={cn('py-1', effects.motionEnabled && 'animate-fade-in')}
              >
                <SkeletonRows rows={5} animated={effects.motionEnabled} />
              </div>
            ) : mods.isPending ? (
              <SkeletonRows rows={5} />
            ) : mods.error && !mods.data ? (
              <ErrorState message={describeError(mods.error)} onRetry={() => void mods.refetch()} />
            ) : (mods.data?.mods.length ?? 0) === 0 ? (
              <EmptyState
                icon={<PuzzleIcon size={40} />}
                title="还没有模组"
                description="用上面的表单登记一个 modid。"
              />
            ) : list.length === 0 ? (
              <EmptyState
                icon={<SearchIcon size={32} />}
                title="没有匹配的模组"
                action={
                  <Button size="sm" variant="secondary" onClick={() => setSearch('')}>
                    清空搜索
                  </Button>
                }
              />
            ) : desktop ? (
              <div className="scroll-slim overflow-x-auto">
                <table className="w-full min-w-[720px] text-sm">
                  <thead className="bg-transparent text-xs tracking-wide text-faint">
                    <tr className="border-b border-line">
                      <th className="px-3 py-2 text-left font-medium">ID</th>
                      <th className="px-3 py-2 text-left font-medium">名字</th>
                      <th className="px-3 py-2 text-right font-medium">大小</th>
                      <th className="px-3 py-2 text-left font-medium">状态</th>
                      <th className="px-3 py-2 text-right font-medium">操作</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-line">
                    {list.map((mod) => {
                      const entry = queueEntryFor(queue.data, mod.id)
                      const percent = entry?.state === 'running' ? entry.percent : null
                      const running = entry?.state === 'running'
                      const pending = entry?.state === 'pending'
                      const downloading = entry?.action === 'download'
                      const inFlight = isDownloadInFlight(mod.id)
                      return (
                      <tr
                        key={mod.id}
                        className="hover:bg-hover/25"
                        style={
                          percent !== null && percent !== undefined
                            ? {
                                background: `linear-gradient(to right, color-mix(in srgb, var(--accent) 12%, transparent) ${percent}%, transparent ${percent}%)`,
                              }
                            : undefined
                        }
                      >
                        <td className="px-3 py-2 font-mono text-xs text-muted">{mod.id}</td>
                        <td className="max-w-[220px] truncate px-3 py-2 text-ink" title={mod.name}>
                          {mod.name || <span className="text-faint">（modinfo 未给名字）</span>}
                        </td>
                        <td className="px-3 py-2 text-right text-muted">{formatKB(mod.size_kb)}</td>
                        <td className="px-3 py-2">
                          <Badge tone={mod.installed ? 'success' : 'warn'}>
                            {mod.installed ? '已下载' : '未下载'}
                          </Badge>
                        </td>
                        <td className="px-3 py-2 text-right">
                          <div className="flex items-center justify-end gap-1.5">
                            <Button
                              size="sm"
                              variant="secondary"
                              icon={<DownloadIcon size={13} />}
                              loading={
                                !mod.installed &&
                                (inFlight ||
                                  (pending && downloading) ||
                                  (running && downloading && percent === null))
                              }
                              disabled={
                                mod.installed ||
                                inFlight ||
                                pending ||
                                (running && downloading)
                              }
                              onClick={() =>
                                enqueue.mutate({ action: 'download', ids: [mod.id] })
                              }
                            >
                              {mod.installed
                                ? '已下载'
                                : running && downloading
                                  ? percent === null
                                    ? '下载…'
                                    : `下载 ${Math.round(percent)}%`
                                  : pending
                                    ? '等待中'
                                    : '下载'}
                            </Button>
                            <Button
                              size="sm"
                              variant="danger"
                              icon={<TrashIcon size={13} />}
                              onClick={() => {
                                setDeleting(mod)
                                setPurge(false)
                                setDeleteError(null)
                              }}
                            >
                              删除
                            </Button>
                          </div>
                        </td>
                      </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="divide-y divide-line">
                {list.map((mod) => {
                  const entry = queueEntryFor(queue.data, mod.id)
                  const percent = entry?.state === 'running' ? entry.percent : null
                  return (
                  <SwipeRow
                    key={mod.id}
                    className="rb-swipe-row"
                    actions={[
                      ...(mod.installed
                        ? []
                        : [
                            {
                              id: 'download',
                              label:
                                entry?.state === 'running'
                                  ? percent === null
                                    ? '下载…'
                                    : `下载 ${Math.round(percent ?? 0)}%`
                                  : entry?.state === 'pending'
                                    ? '等待中'
                                    : '下载',
                              icon: <DownloadIcon size={16} />,
                              color: accent,
                            },
                          ]),
                      {
                        id: 'delete',
                        label: '删除',
                        icon: <TrashIcon size={16} />,
                        color: '#c0242c',
                      },
                    ]}
                    actionColor={accent}
                    rowColor="transparent"
                    drawerColor="var(--surface)"
                    textColor="var(--text)"
                    height={106}
                    radius={10}
                    fullSwipe={false}
                    onAction={(action) => {
                      if (action.id === 'download')
                        enqueue.mutate({ action: 'download', ids: [mod.id] })
                      else {
                        setDeleting(mod)
                        setPurge(false)
                        setDeleteError(null)
                      }
                    }}
                  >
                    <div
                      className="relative min-w-0 flex-1 py-1"
                      style={
                        percent !== null && percent !== undefined
                          ? {
                              background: `linear-gradient(to right, color-mix(in srgb, var(--accent) 12%, transparent) ${percent}%, transparent ${percent}%)`,
                            }
                          : undefined
                      }
                    >
                      <div className="flex items-center gap-2">
                        <span className="truncate text-sm font-semibold text-ink">
                          {mod.name || '（无名字）'}
                        </span>
                        <Badge tone={mod.installed ? 'success' : 'warn'} className="ml-auto">
                          {mod.installed ? '已下载' : '未下载'}
                        </Badge>
                      </div>
                      <p className="mt-0.5 font-mono text-[10px] text-faint">
                        {mod.id} · {formatKB(mod.size_kb)}
                      </p>
                    </div>
                  </SwipeRow>
                  )
                })}
              </div>
            )}
            </div>
          </Card>

        </div>
      </div>

      <Dialog
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        title={`删除模组 ${deleting?.name || deleting?.id || ''}`}
        description="删除目录并移除 setup 登记；可选同时清理各 shard 的 modoverrides.lua（后端先备份 .bak）。"
        footer={
          <>
            <Button variant="ghost" onClick={() => setDeleting(null)} disabled={remove.isPending}>
              取消
            </Button>
            <Button
              variant="danger"
              loading={remove.isPending}
              onClick={() => deleting && remove.mutate(deleting)}
            >
              确认删除
            </Button>
          </>
        }
      >
        <div className="grid gap-3">
          <ToastOnChange message={deleteError} />
          <Card padded radius={8} className="!rounded-lg !px-3 !py-2">
            <p className="font-mono text-sm text-ink">{deleting?.id}</p>
            <p className="mt-0.5 text-sm text-muted">{deleting?.name || '（无名字）'}</p>
          </Card>
          <Checkbox
            checked={purge}
            onChange={setPurge}
            label="purge overrides（同时清理 modoverrides.lua）"
          />
          <p className="text-sm text-faint">
            清理时目标为全部 shard；若只想清理单个 shard，可用 CLI 或后端接口。
          </p>
        </div>
      </Dialog>
    </div>
  )
}

/** 后端接受数字 id 或创意工坊 URL；前端只负责取出其中的数字串。 */
function extractModId(raw: string): string {
  const text = raw.trim()
  if (!text) return ''
  const fromQuery = text.match(/[?&]id=(\d+)/)
  if (fromQuery) return fromQuery[1]
  const digits = text.match(/\d+/)
  return digits ? digits[0] : ''
}
