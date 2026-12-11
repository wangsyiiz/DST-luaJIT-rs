import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useActiveSaveQuery, useSavesQuery } from '../app/queries'
import { useEffects } from '../app/effects'
import { ArchiveIcon, RefreshIcon } from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import ScrollStack, { ScrollStackItem } from '../components/rb/ScrollStack/ScrollStack'
import { EmptyState, ErrorBanner, ErrorState, SkeletonRows } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { SaveConfigPanel } from '../features/saves/SaveConfigPanel'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import type { SaveEntry } from '../lib/api/types'
import { cn, formatMB, formatTimeAgo, formatUnixTime } from '../lib/format'

export function SavesPage() {
  const queryClient = useQueryClient()
  const saves = useSavesQuery()
  const active = useActiveSaveQuery()
  const effects = useEffects()
  const [selected, setSelected] = useState<string | null>(null)
  const [notice, setNotice] = useState<{ tone: 'success' | 'warn'; text: string } | null>(null)

  const list = saves.data ?? []
  const derived =
    selected && list.some((save) => save.cluster === selected)
      ? selected
      : active.data && list.some((save) => save.cluster === active.data)
        ? active.data
        : (list.find((save) => save.size_mb > 0)?.cluster ?? list[0]?.cluster ?? null)
  const selectedSave = list.find((save) => save.cluster === derived) ?? null
  const configPanels = selectedSave
    ? [
        { key: 'cluster', shard: null as string | null },
        ...selectedSave.shards.map((shard) => ({ key: shard.name, shard: shard.name })),
      ]
    : []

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
                <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-2">
                  {saves.isPending ? (
                    <SkeletonRows rows={5} />
                  ) : list.length === 0 ? (
                    <EmptyState
                      icon={<ArchiveIcon size={36} />}
                      title="saves-root 下没有 Cluster_*"
                      description="用 dstjit serve --saves-root 指向包含 Cluster_* 的目录；也可以先用一份现成存档。"
                    />
                  ) : (
                    <div className="flex flex-col gap-1.5">
                      {list.map((save) => (
                        <SaveRow
                          key={save.cluster}
                          save={save}
                          selected={save.cluster === derived}
                          applying={apply.isPending && apply.variables === save.cluster}
                          onSelect={() => setSelected(save.cluster)}
                          onApply={() => apply.mutate(save.cluster)}
                        />
                      ))}
                    </div>
                  )}
                </div>
              </Card>

              {selectedSave ? (
                <Card enterIndex={1} className="flex min-h-0 flex-col overflow-hidden">
                  <div className="border-b border-line px-3.5 py-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-md font-semibold text-ink">{selectedSave.cluster}</span>
                      {selectedSave.active ? <Badge tone="success">active</Badge> : null}
                      {selectedSave.running ? (
                        <Badge tone="info">
                          <StatusDot tone="info" pulse />
                          running
                        </Badge>
                      ) : null}
                      <span className="text-sm text-faint">
                        {selectedSave.shards.length} shards · {formatMB(selectedSave.size_mb)} ·{' '}
                        {formatTimeAgo(selectedSave.mtime)}
                      </span>
                    </div>
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      {!selectedSave.active ? (
                        <Button
                          size="sm"
                          variant="primary"
                          className="ml-auto"
                          loading={apply.isPending && apply.variables === selectedSave.cluster}
                          onClick={() => apply.mutate(selectedSave.cluster)}
                        >
                          应用此存档
                        </Button>
                      ) : (
                        <Badge tone="success" className="ml-auto">
                          已应用
                        </Badge>
                      )}
                    </div>
                  </div>
                  {effects.motionEnabled ? (
                    <ScrollStack
                      useWindowScroll={false}
                      smoothScroll
                      snap={false}
                      className="min-h-0 flex-1 rb-save-stack"
                      itemDistance={48}
                      itemStackDistance={12}
                      stackPosition="8%"
                      itemScale={0.02}
                      baseScale={0.96}
                      dimAmount={0.08}
                    >
                      {configPanels.map((panel) => (
                        <ScrollStackItem key={panel.key} itemClassName="rb-scroll-card">
                          <SaveConfigPanel cluster={selectedSave.cluster} shard={panel.shard} />
                        </ScrollStackItem>
                      ))}
                    </ScrollStack>
                  ) : (
                    <div className="scroll-slim flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-2">
                      {configPanels.map((panel) => (
                        <div key={panel.key} className="rounded-xl border border-line bg-transparent">
                          <SaveConfigPanel cluster={selectedSave.cluster} shard={panel.shard} />
                        </div>
                      ))}
                    </div>
                  )}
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
  save,
  selected,
  applying,
  onSelect,
  onApply,
}: {
  save: SaveEntry
  selected: boolean
  applying: boolean
  onSelect: () => void
  onApply: () => void
}) {
  return (
    <div
      className={cn(
        'rounded-lg border transition-colors',
        selected ? 'border-accent/40 bg-hover/40' : 'border-line bg-transparent hover:bg-hover/25',
      )}
    >
      <div className="flex items-start gap-2 p-2.5">
        <button type="button" className="min-w-0 flex-1 text-left" onClick={onSelect}>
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
