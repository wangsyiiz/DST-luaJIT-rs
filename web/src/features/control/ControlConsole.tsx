import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router-dom'
import { useActiveSaveQuery, useSavesQuery, useStateQuery } from '../../app/queries'
import {
  ArchiveIcon,
  ArrowRightIcon,
  PlayIcon,
  PowerIcon,
  StopIcon,
} from '../../components/icons'
import { Badge, StatusDot } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { Dialog } from '../../components/ui/Dialog'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { ErrorBanner } from '../../components/ui/State'
import { toast } from '../../components/ui/toast'
import { describeError } from '../../lib/api/client'
import { api } from '../../lib/api/endpoints'
import { formatUptime } from '../../lib/format'

type Vm = 'jit' | 'puc'

export function ControlConsole() {
  const queryClient = useQueryClient()
  const state = useStateQuery()
  const active = useActiveSaveQuery()
  const saves = useSavesQuery()
  const [vmOverride, setVmOverride] = useState<Vm | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [confirmStop, setConfirmStop] = useState(false)

  const running = state.data?.running ?? false
  const activeCluster = active.data ?? null
  const activeEntry = saves.data?.find((save) => save.cluster === activeCluster) ?? null
  const restartPending = running && activeCluster !== null && state.data?.cluster !== activeCluster
  const vm: Vm = vmOverride ?? (state.data?.vm === 'puc' ? 'puc' : 'jit')
  const uptime = formatUptime(state.data?.uptime_s ?? 0)

  async function refreshAll() {
    await queryClient.invalidateQueries()
  }

  const start = useMutation({
    mutationFn: (selectedVm: Vm) => api.start({ vm: selectedVm, shard: 'all' }),
    onSuccess: async (result) => {
      setActionError(null)
      toast.success(`已启动 ${result.cluster}（vm=${result.vm}）`)
      await refreshAll()
    },
    onError: (error) => setActionError(describeError(error)),
  })

  const stop = useMutation({
    mutationFn: () => api.stop({ graceful: true, timeout_s: 10 }),
    onSuccess: async () => {
      setActionError(null)
      setConfirmStop(false)
      toast.success('已请求停止实例')
      await refreshAll()
    },
    onError: (error) => {
      setActionError(describeError(error))
      setConfirmStop(false)
    },
  })

  return (
    <Card className="overflow-hidden">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <PowerIcon size={15} className="text-faint" />
            启停控制台
          </span>
        }
        subtitle="启动使用已应用的存档；同一时刻只允许一个受控实例。"
        aside={
          <div className="flex items-center gap-2">
            {running ? (
              <span className="inline-flex h-7 items-center rounded-md border border-line bg-transparent px-2 font-mono text-sm font-semibold text-ink">
                {vm.toUpperCase()}
              </span>
            ) : (
              <SegmentedTabs
                ariaLabel="选择启动 VM"
                items={[
                  { value: 'jit', label: 'JIT' },
                  { value: 'puc', label: 'PUC' },
                ]}
                value={vm}
                onChange={(next) => setVmOverride(next as Vm)}
              />
            )}
            <span className="text-faint">|</span>
            <Badge tone={running ? 'success' : 'neutral'}>
              <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
              {running ? 'running' : 'stopped'}
            </Badge>
          </div>
        }
      />

      <div className="flex flex-col gap-2.5 p-3">
        {actionError ? <ErrorBanner message={actionError} /> : null}
        {active.error ? (
          <ErrorBanner
            message={`读取已应用存档失败：${describeError(active.error)}`}
            onRetry={() => void active.refetch()}
          />
        ) : null}
        {restartPending ? (
          <div className="rounded-lg border border-warn/35 border-l-[3px] bg-transparent px-3 py-2 text-sm text-ink">
            已应用 <span className="font-mono">{activeCluster}</span>，但当前实例仍在{' '}
            <span className="font-mono">{state.data?.cluster}</span> 上运行；需先停止再启动。
          </div>
        ) : null}

        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-line bg-transparent px-3 py-2.5">
          <span className="grid size-9 shrink-0 place-items-center rounded-lg border border-line bg-transparent text-ink">
            <PowerIcon size={17} />
          </span>
          <div className="min-w-0">
            <p className="text-sm text-muted">
              将以{' '}
              <span className="font-mono text-md font-semibold text-ink">
                {active.isPending ? '读取中…' : (activeCluster ?? '（未选择存档）')}
              </span>{' '}
              启动
            </p>
            <p className="mt-0.5 truncate text-xs text-faint">
              {activeEntry
                ? `${activeEntry.shards.map((shard) => shard.name).join(' + ')} · ${activeEntry.size_mb.toFixed(2)} MB`
                : '启动不带 cluster 参数时，后端只使用 active_cluster'}
            </p>
          </div>

          <div className="ml-auto flex flex-wrap items-center gap-2">
            {activeCluster ? (
              <span className="inline-flex items-center gap-1.5 rounded-md border border-line bg-transparent px-2 py-1 text-sm text-ink">
                <ArchiveIcon size={13} className="text-faint" />
                <span className="font-mono">{activeCluster}</span>
              </span>
            ) : active.isPending ? null : (
              <>
                <span className="text-xs text-warn-text">未选择存档</span>
                <Link
                  to="/saves"
                  className="inline-flex h-7 items-center gap-1.5 rounded-lg border border-line-strong bg-transparent px-2.5 text-sm text-ink hover:bg-hover/30"
                >
                  去存档页
                  <ArrowRightIcon size={12} />
                </Link>
              </>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <Button
            variant={running ? 'danger' : 'primary'}
            icon={running ? <StopIcon size={13} /> : <PlayIcon size={13} />}
            loading={running ? stop.isPending : start.isPending}
            disabled={!running && (!activeCluster || active.isPending)}
            onClick={() => {
              if (running) setConfirmStop(true)
              else start.mutate(vm)
            }}
            className="min-w-[190px]"
          >
            {running ? (
              <span className="inline-flex items-center gap-2">
                <span className="tnum font-mono">{uptime}</span>
                <span className="opacity-50">|</span>
                <span>停止</span>
              </span>
            ) : (
              '启动'
            )}
          </Button>
          {!activeCluster && !active.isPending ? (
            <span className="text-xs text-faint">启动按钮已禁用：先应用存档。</span>
          ) : null}
          <span className="ml-auto truncate text-xs text-faint" title={Object.entries(state.data?.pids ?? {}).map(([name, pid]) => `${name}:${pid}`).join('  ')}>
            PIDs：{Object.keys(state.data?.pids ?? {}).length > 0
              ? Object.entries(state.data?.pids ?? {})
                  .map(([name, pid]) => `${name}:${pid}`)
                  .join('  ')
              : '—'}
          </span>
        </div>
      </div>

      <Dialog
        open={confirmStop}
        onClose={() => {
          if (!stop.isPending) setConfirmStop(false)
        }}
        title="确认停止实例"
        description="会先向所有 shard 发 SIGTERM，超时后 SIGKILL。"
        footer={
          <>
            <Button variant="ghost" onClick={() => setConfirmStop(false)} disabled={stop.isPending}>
              取消
            </Button>
            <Button variant="danger" loading={stop.isPending} onClick={() => stop.mutate()}>
              确认停止
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          当前实例：<span className="font-mono text-ink">{state.data?.cluster ?? '—'}</span>
          {Object.keys(state.data?.pids ?? {}).length > 0
            ? `（${Object.keys(state.data?.pids ?? {}).join(', ')}）`
            : ''}
        </p>
      </Dialog>
    </Card>
  )
}
