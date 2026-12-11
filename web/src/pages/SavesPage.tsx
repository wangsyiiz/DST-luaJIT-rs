import { useRef, useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useActiveSaveQuery, useSavesQuery } from '../app/queries'
import { ArchiveIcon, RefreshIcon, SearchIcon, XIcon } from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { TextInput } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { EmptyState, ErrorBanner, ErrorState, SkeletonRows } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { SaveConfigPanel } from '../features/saves/SaveConfigPanel'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type { SaveEntry } from '../lib/api/types'
import { useDebouncedValue } from '../lib/useDebouncedValue'
import { cn, formatMB, formatTimeAgo, formatUnixTime } from '../lib/format'

export function SavesPage() {
  const queryClient = useQueryClient()
  const saves = useSavesQuery()
  const active = useActiveSaveQuery()
  const [selected, setSelected] = useState<string | null>(null)
  const [configTab, setConfigTab] = useState<{ cluster: string | null; tab: string }>({
    cluster: null,
    tab: 'cluster',
  })
  const [search, setSearch] = useState('')
  const listRef = useRef<HTMLDivElement | null>(null)
  const [notice, setNotice] = useState<{ tone: 'success' | 'warn'; text: string } | null>(null)

  const list = saves.data ?? []
  const debouncedSearch = useDebouncedValue(search, 250).trim().toLowerCase()
  const filteredList = debouncedSearch
    ? list.filter((save) => save.cluster.toLowerCase().includes(debouncedSearch))
    : list
  const derived =
    selected && list.some((save) => save.cluster === selected)
      ? selected
      : active.data && list.some((save) => save.cluster === active.data)
        ? active.data
        : (list.find((save) => save.size_mb > 0)?.cluster ?? list[0]?.cluster ?? null)
  const selectedSave = list.find((save) => save.cluster === derived) ?? null
  const configTabs = selectedSave
    ? [
        {
          value: 'cluster',
          label: (
            <span className="inline-flex items-center gap-1.5">
              集群配置
              <span className="text-xs opacity-70">cluster.ini</span>
            </span>
          ),
        },
        ...selectedSave.shards.map((shard) => ({
          value: shard.name,
          label: (
            <span className="inline-flex items-center gap-1.5">
              {shard.name}
              <span className="text-xs opacity-70">server.ini</span>
            </span>
          ),
        })),
      ]
    : []
  // 切到别的 cluster 时 derive 回「集群配置」，不需要 effect 里 setState。
  const activeTab =
    configTab.cluster === selectedSave?.cluster &&
    configTab.tab !== 'cluster' &&
    selectedSave?.shards.some((shard) => shard.name === configTab.tab)
      ? configTab.tab
      : 'cluster'

  function focusRow(index: number) {
    const rows = listRef.current?.querySelectorAll<HTMLButtonElement>('[data-save-row]')
    if (!rows || rows.length === 0) return
    rows[Math.max(0, Math.min(rows.length - 1, index))]?.focus()
  }

  const apply = useMutation({
    mutationFn: (cluster: string) => api.applySave(cluster),
    onSuccess: async (result) => {
      setNotice({
        tone: result.restart_required ? 'warn' : 'success',
        text: result.restart_required
          ? `已应用 ${result.active_cluster}${result.message ? `：${result.message}` : '；先停再启才会生效。'}`
          : `已应用 ${result.active_cluster}。监控页的启停控制台现在会以它启动。`,
      })
      toast.success(`已应用存档 ${result.active_cluster}`)
      await queryClient.invalidateQueries({ queryKey: ['saves'] })
      await queryClient.invalidateQueries({ queryKey: ['state'] })
      await queryClient.invalidateQueries({ queryKey: ['metrics'] })
    },
    onError: (error) => {
      setNotice({ tone: 'warn', text: describeError(error) })
    },
  })

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageHeader
        eyebrow="Saves"
        title="存档"
        description="saves-root 下的 Cluster_*；应用后监控页的启停控制台会使用 active_cluster。"
        actions={
          <>
            <Badge tone={active.data ? 'success' : 'warn'}>
              <StatusDot tone={active.data ? 'success' : 'warn'} />
              {active.data ? `active: ${active.data}` : '未应用存档'}
            </Badge>
            <IconButton
              label="刷新存档列表"
              onClick={() => {
                void saves.refetch()
                void active.refetch()
              }}
            >
              <RefreshIcon size={14} />
            </IconButton>
          </>
        }
      />

      <div className="min-h-0 flex-1 p-4">
        <div className="mx-auto flex h-full min-h-0 max-w-[1500px] flex-col gap-3">
          {notice ? (
            <div
              className={cn(
                'flex shrink-0 items-start gap-2 rounded-lg border px-3.5 py-2.5 text-base text-ink',
                notice.tone === 'warn'
                  ? 'border-warn/35 border-l-[3px] bg-transparent'
                  : 'border-success/35 border-l-[3px] bg-transparent',
              )}
            >
              {notice.text}
              <button
                type="button"
                className="ml-auto shrink-0 text-sm text-faint hover:text-ink"
                onClick={() => setNotice(null)}
              >
                关闭
              </button>
            </div>
          ) : null}
          {saves.error ? (
            <ErrorBanner
              className="shrink-0"
              message={describeError(saves.error)}
              onRetry={() => void saves.refetch()}
            />
          ) : null}
          {!active.data && !active.isPending ? (
            <div className="shrink-0 rounded-lg border border-warn/35 border-l-[3px] bg-transparent px-3.5 py-2.5 text-base text-ink">
              当前没有已应用的存档；监控页的启动按钮会保持禁用。在右侧列表点「应用」选择一个 Cluster_*。
            </div>
          ) : null}

          {saves.error && !saves.data ? (
            <ErrorState message={describeError(saves.error)} onRetry={() => void saves.refetch()} />
          ) : (
            <div className="grid min-h-0 flex-1 grid-rows-[minmax(0,0.85fr)_minmax(0,1.15fr)] gap-3 xl:grid-cols-[380px_minmax(0,1fr)] xl:grid-rows-1">
              <Card enterIndex={0} className="flex min-h-0 flex-col overflow-hidden">
                <CardHeader
                  title="存档列表"
                  subtitle={`${list.length} 个 Cluster_* · 每 5s 刷新`}
                  aside={<Badge tone="neutral">{list.filter((save) => save.active).length} active</Badge>}
                />
                <div className="shrink-0 border-b border-line p-2">
                  <div className="relative">
                    <SearchIcon
                      size={14}
                      className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-faint"
                    />
                    <TextInput
                      value={search}
                      placeholder="搜索 cluster…"
                      aria-label="搜索存档"
                      className="pr-8 pl-8"
                      onChange={(event) => setSearch(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === 'ArrowDown') {
                          event.preventDefault()
                          focusRow(0)
                        } else if (event.key === 'Enter' && filteredList.length > 0) {
                          event.preventDefault()
                          setSelected(filteredList[0].cluster)
                          focusRow(0)
                        } else if (event.key === 'Escape') {
                          setSearch('')
                        }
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
                  <p className="mt-1.5 px-0.5 text-xs text-faint">
                    匹配 {filteredList.length} / 共 {list.length}
                  </p>
                </div>
                <div ref={listRef} className="scroll-slim min-h-0 flex-1 overflow-y-auto p-2">
                  {saves.isPending ? (
                    <SkeletonRows rows={5} />
                  ) : list.length === 0 ? (
                    <EmptyState
                      icon={<ArchiveIcon size={36} />}
                      title="saves-root 下没有 Cluster_*"
                      description="用 dstjit serve --saves-root 指向包含 Cluster_* 的目录；也可以先用一份现成存档。"
                    />
                  ) : filteredList.length === 0 ? (
                    <EmptyState
                      icon={<SearchIcon size={32} />}
                      title="没有匹配的存档"
                      description={`没有 cluster 名包含 “${search.trim()}”。`}
                      action={
                        <Button size="sm" variant="secondary" onClick={() => setSearch('')}>
                          清空搜索
                        </Button>
                      }
                    />
                  ) : (
                    <div className="flex flex-col gap-1.5">
                      {filteredList.map((save, index) => (
                        <SaveRow
                          key={save.cluster}
                          index={index}
                          save={save}
                          selected={save.cluster === derived}
                          applying={apply.isPending && apply.variables === save.cluster}
                          onSelect={() => setSelected(save.cluster)}
                          onApply={() => apply.mutate(save.cluster)}
                          onNavigate={focusRow}
                        />
                      ))}
                    </div>
                  )}
                </div>
              </Card>

              {selectedSave ? (
                <Card enterIndex={1} className="flex min-h-0 flex-col overflow-hidden">
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 border-b border-line px-3.5 py-2">
                    <span
                      className="min-w-0 truncate text-md font-semibold text-ink"
                      title={selectedSave.cluster}
                    >
                      {selectedSave.cluster}
                    </span>
                    {selectedSave.active ? (
                      <Badge tone="success" className="shrink-0">
                        active
                      </Badge>
                    ) : null}
                    {selectedSave.running ? (
                      <Badge tone="info" className="shrink-0">
                        <StatusDot tone="info" pulse />
                        running
                      </Badge>
                    ) : null}
                    <span className="min-w-0 truncate text-sm text-faint">
                      {selectedSave.shards.length} shards · {formatMB(selectedSave.size_mb)} ·{' '}
                      {formatTimeAgo(selectedSave.mtime)}
                    </span>
                    <div className="ml-auto flex shrink-0 items-center gap-2">
                      {selectedSave.active ? (
                        <Badge tone="success">已应用</Badge>
                      ) : (
                        <Button
                          size="sm"
                          variant="primary"
                          loading={apply.isPending && apply.variables === selectedSave.cluster}
                          onClick={() => apply.mutate(selectedSave.cluster)}
                        >
                          应用此存档
                        </Button>
                      )}
                      <IconButton
                        label="刷新当前存档"
                        onClick={() => {
                          void saves.refetch()
                          void active.refetch()
                        }}
                      >
                        <RefreshIcon size={14} />
                      </IconButton>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2">
                    <SegmentedTabs
                      ariaLabel="存档表单"
                      items={configTabs}
                      value={activeTab}
                      onChange={(next) => setConfigTab({ cluster: selectedSave.cluster, tab: next })}
                    />
                  </div>
                  <div className="scroll-slim flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-2">
                    <Card enterIndex={0} className="shrink-0">
                      <SaveConfigPanel
                        key={activeTab}
                        cluster={selectedSave.cluster}
                        shard={activeTab === 'cluster' ? null : activeTab}
                      />
                    </Card>
                  </div>
                </Card>
              ) : (
                <Card enterIndex={1} className="grid min-h-0 place-items-center overflow-hidden">
                  <EmptyState
                    icon={<ArchiveIcon size={40} />}
                    title="选中一个存档"
                    description="左侧列表选中 cluster 后，这里会显示 cluster.ini 与各 shard 的 server.ini 表单。"
                  />
                </Card>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

function SaveRow({
  index,
  save,
  selected,
  applying,
  onSelect,
  onApply,
  onNavigate,
}: {
  index: number
  save: SaveEntry
  selected: boolean
  applying: boolean
  onSelect: () => void
  onApply: () => void
  onNavigate: (index: number) => void
}) {
  return (
    <div
      className={cn(
        'rounded-lg border transition-colors',
        selected ? 'border-accent/40 bg-hover/40' : 'border-line bg-transparent hover:bg-hover/25',
      )}
    >
      <div className="flex items-start gap-2 p-2.5">
        <button
          type="button"
          data-save-row={index}
          className="min-w-0 flex-1 rounded text-left focus-visible:outline-2 focus-visible:outline-offset-2"
          onClick={onSelect}
          onKeyDown={(event) => {
            if (event.key === 'ArrowDown') {
              event.preventDefault()
              onNavigate(index + 1)
            } else if (event.key === 'ArrowUp') {
              event.preventDefault()
              onNavigate(index - 1)
            }
          }}
        >
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-semibold text-ink">{save.cluster}</span>
            {save.active ? <Badge tone="success">ACTIVE</Badge> : null}
            {save.running ? (
              <Badge tone="info">
                <StatusDot tone="info" pulse />
                RUNNING
              </Badge>
            ) : null}
          </div>
          <p className="mt-1 text-xs text-faint">
            {save.shards.length} shards · {formatMB(save.size_mb)} · {formatUnixTime(save.mtime)}
          </p>
          <div className="mt-1.5 flex flex-wrap gap-1">
            {save.shards.map((shard) => (
              <span
                key={shard.name}
                className="rounded border border-line bg-transparent px-1.5 py-px font-mono text-xs text-muted"
              >
                {shard.name}
                {shard.is_master ? ' · master' : ''}
              </span>
            ))}
          </div>
        </button>
        <Button
          size="sm"
          variant={save.active ? 'ghost' : 'secondary'}
          loading={applying}
          disabled={save.active || applying}
          onClick={onApply}
        >
          {save.active ? '已应用' : '应用'}
        </Button>
      </div>
    </div>
  )
}
