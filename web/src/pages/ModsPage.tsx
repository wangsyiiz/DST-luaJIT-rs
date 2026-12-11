import { useMemo, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useActiveSaveQuery, useSavesQuery } from '../app/queries'
import { useTheme } from '../app/theme-context'
import { useMediaQuery } from '../lib/useMediaQuery'
import { DownloadIcon, PuzzleIcon, RefreshIcon, TrashIcon } from '../components/icons'
import { Badge } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { Checkbox, Field, TextInput } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { EmptyState, ErrorBanner, ErrorState, SkeletonRows } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type { ModRecord } from '../lib/api/types'
import { cn, formatKB } from '../lib/format'
import SwipeRow from '../components/rb/SwipeRow/SwipeRow'

export function ModsPage() {
  const queryClient = useQueryClient()
  const theme = useTheme()
  const desktop = useMediaQuery('(min-width: 901px)')
  const mods = useQuery({
    queryKey: ['mods'],
    queryFn: ({ signal }) => api.mods(signal),
    refetchInterval: 10_000,
  })
  const active = useActiveSaveQuery()
  const saves = useSavesQuery()
  const activeEntry = saves.data?.find((save) => save.cluster === active.data) ?? null

  const shards = useMemo(() => {
    const fromSave = activeEntry?.shards.map((shard) => shard.name) ?? []
    if (fromSave.length > 0) return fromSave
    const fromMods = Object.keys(mods.data?.mods[0]?.enabled ?? {})
    return fromMods
  }, [activeEntry, mods.data])

  const [modid, setModid] = useState('')
  const [enable, setEnable] = useState(true)
  const [allShards, setAllShards] = useState(true)
  const [picked, setPicked] = useState<string[]>([])
  const [addError, setAddError] = useState<string | null>(null)
  const [deleting, setDeleting] = useState<ModRecord | null>(null)
  const [purge, setPurge] = useState(false)
  const [deleteError, setDeleteError] = useState<string | null>(null)
  const [downloadingId, setDownloadingId] = useState<string | null>(null)

  const effectivePicked = picked.filter((name) => shards.includes(name))
  const targets = enable ? (allShards ? ['all'] : effectivePicked) : []
  const accent = theme.mode === 'dark' ? '#dedede' : '#171717'

  const add = useMutation({
    mutationFn: async () => {
      const id = extractModId(modid)
      if (!id) throw new Error('modid 必须是数字或包含数字的创意工坊 URL')
      if (enable && !allShards && effectivePicked.length === 0) {
        throw new Error('启用时必须至少选择一个 shard（或勾选「全部 shard」）')
      }
      if (!enable) {
        return api.addMod({ id, enable: false })
      }
      let last: ModRecord | null = null
      for (const shard of targets) {
        last = await api.addMod({ id, enable: true, shard })
      }
      return last
    },
    onSuccess: async (result) => {
      setAddError(null)
      setModid('')
      toast.success(
        result
          ? `已添加 ${result.id}${result.enabled_now?.length ? `，启用：${result.enabled_now.join(', ')}` : ''}`
          : '已添加模组',
      )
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

  const download = useMutation({
    mutationFn: (mod: ModRecord) => api.addMod({ id: mod.id, enable: false }),
    onMutate: (mod) => setDownloadingId(mod.id),
    onSuccess: async (result) => {
      toast.success(`已安装 ${result.id}`)
      await queryClient.invalidateQueries({ queryKey: ['mods'] })
    },
    onError: (error) => toast.error(`下载失败：${describeError(error)}`),
    onSettled: () => setDownloadingId(null),
  })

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
          <>
            <Badge tone={active.data ? 'success' : 'warn'}>
              {active.data ? `active: ${active.data}` : '未应用存档'}
            </Badge>
            <IconButton label="刷新模组列表" onClick={() => void mods.refetch()}>
              <RefreshIcon size={14} />
            </IconButton>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-6xl flex-col gap-3">
          {mods.error ? (
            <ErrorBanner message={describeError(mods.error)} onRetry={() => void mods.refetch()} />
          ) : null}
          {!active.data && !active.isPending ? (
            <div className="rounded-lg border border-warn/35 border-l-[3px] bg-transparent px-3.5 py-2.5 text-base text-ink">
              未应用存档：后端无法解析 shard，列表里的启用状态可能为空；新增启用也会被后端拒绝。
              先在「存档」页应用一个 Cluster_*。
            </div>
          ) : null}

          <Card enterIndex={0} className="overflow-hidden">
            <CardHeader title="新增模组" subtitle="写 setup 登记；enable=true 时同时写选中 shard 的 override" />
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
              <div className="flex flex-wrap items-center gap-4">
                <Checkbox checked={enable} onChange={setEnable} label="添加后启用" />
                <Checkbox
                  checked={allShards}
                  onChange={(next) => {
                    setAllShards(next)
                    if (next) setPicked([])
                  }}
                  label="全部 shard"
                  disabled={!enable}
                />
                <div className={cn('flex flex-wrap items-center gap-3', !enable && 'opacity-50')}>
                  {shards.map((name) => (
                    <Checkbox
                      key={name}
                      checked={allShards || effectivePicked.includes(name)}
                      disabled={!enable || allShards}
                      onChange={(next) => {
                        setAllShards(false)
                        setPicked((prev) =>
                          next
                            ? [...new Set([...prev, name])]
                            : prev.filter((item) => item !== name),
                        )
                      }}
                      label={name}
                    />
                  ))}
                </div>
              </div>
            </div>
          </Card>

          <Card enterIndex={1} className="overflow-hidden">
            <CardHeader
              title="模组列表"
              subtitle="id / 名字 / 大小 / 各 shard 启用状态"
              aside={<Badge tone="neutral">{mods.data?.mods.length ?? 0} 个</Badge>}
            />
            {mods.isPending ? (
              <SkeletonRows rows={5} />
            ) : mods.error && !mods.data ? (
              <ErrorState message={describeError(mods.error)} onRetry={() => void mods.refetch()} />
            ) : (mods.data?.mods.length ?? 0) === 0 ? (
              <EmptyState
                icon={<PuzzleIcon size={40} />}
                title="还没有模组"
                description="用上面的表单登记一个 modid。下载文件仍走 `dstjit mod add`；这里只管理登记与 enabled。"
              />
            ) : desktop ? (
              <div className="scroll-slim overflow-x-auto">
                <table className="w-full min-w-[720px] text-sm">
                  <thead className="bg-transparent text-xs tracking-wide text-faint">
                    <tr className="border-b border-line">
                      <th className="px-3 py-2 text-left font-medium">ID</th>
                      <th className="px-3 py-2 text-left font-medium">名字</th>
                      <th className="px-3 py-2 text-right font-medium">大小</th>
                      <th className="px-3 py-2 text-left font-medium">shard 启用</th>
                      <th className="px-3 py-2 text-left font-medium">状态</th>
                      <th className="px-3 py-2 text-right font-medium">操作</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-line">
                    {mods.data?.mods.map((mod) => (
                      <tr key={mod.id} className="hover:bg-hover/25">
                        <td className="px-3 py-2 font-mono text-xs text-muted">{mod.id}</td>
                        <td className="max-w-[220px] truncate px-3 py-2 text-ink" title={mod.name}>
                          {mod.name || <span className="text-faint">（modinfo 未给名字）</span>}
                        </td>
                        <td className="px-3 py-2 text-right text-muted">{formatKB(mod.size_kb)}</td>
                        <td className="px-3 py-2">
                          <div className="flex flex-wrap gap-1">
                            {(shards.length > 0 ? shards : Object.keys(mod.enabled)).map((shard) => (
                              <span
                                key={shard}
                                className={cn(
                                  'rounded border px-1.5 py-px text-xs',
                                  mod.enabled[shard]
                                    ? 'border-success/30 bg-success/10 text-success-text'
                                    : 'border-line bg-transparent text-faint',
                                )}
                              >
                                {shard} {mod.enabled[shard] ? '开' : '关'}
                              </span>
                            ))}
                            {Object.keys(mod.enabled).length === 0 && shards.length === 0 ? (
                              <span className="text-xs text-faint">—</span>
                            ) : null}
                          </div>
                        </td>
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
                              loading={downloadingId === mod.id}
                              disabled={mod.installed || downloadingId !== null}
                              onClick={() => download.mutate(mod)}
                            >
                              {mod.installed ? '已下载' : '下载'}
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
                    ))}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="divide-y divide-line">
                {mods.data?.mods.map((mod) => (
                  <SwipeRow
                    key={mod.id}
                    className="rb-swipe-row"
                    actions={[
                      ...(mod.installed
                        ? []
                        : [
                            {
                              id: 'download',
                              label: '下载',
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
                      if (action.id === 'download') download.mutate(mod)
                      else {
                        setDeleting(mod)
                        setPurge(false)
                        setDeleteError(null)
                      }
                    }}
                  >
                    <div className="min-w-0 flex-1 py-1">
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
                      <div className="mt-1 flex flex-wrap gap-1">
                        {(shards.length > 0 ? shards : Object.keys(mod.enabled)).map((shard) => (
                          <span
                            key={shard}
                            className={cn(
                              'rounded border px-1.5 py-px text-xs',
                              mod.enabled[shard]
                                ? 'border-success/30 bg-success/10 text-success-text'
                                : 'border-line bg-transparent text-faint',
                            )}
                          >
                            {shard} {mod.enabled[shard] ? '开' : '关'}
                          </span>
                        ))}
                      </div>
                    </div>
                  </SwipeRow>
                ))}
              </div>
            )}
          </Card>

          <p className="text-xs text-faint">
            新增写 <code className="font-mono">dedicated_server_mods_setup.lua</code> 与{' '}
            <code className="font-mono">modoverrides.lua</code> 的 enabled；每行「下载」调用{' '}
            <code className="font-mono">POST /api/mods/add {"{id, enable:false}"}</code>，只安装不启用。
          </p>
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
          {deleteError ? <ErrorBanner message={deleteError} /> : null}
          <div className="rounded-lg border border-line bg-transparent px-3 py-2">
            <p className="font-mono text-sm text-ink">{deleting?.id}</p>
            <p className="mt-0.5 text-sm text-muted">{deleting?.name || '（无名字）'}</p>
          </div>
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
