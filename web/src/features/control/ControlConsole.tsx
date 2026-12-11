import { useState, type ReactNode } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router-dom'
import { useActiveSaveQuery, useSavesQuery, useStateQuery } from '../../app/queries'
import {
  ArrowRightIcon,
  ClockIcon,
  PlayIcon,
  PowerIcon,
  ServerIcon,
  StopIcon,
  TerminalIcon,
} from '../../components/icons'
import { Badge, StatusDot } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { ErrorBanner, LoadingBlock } from '../../components/ui/State'
import { toast } from '../../components/ui/toast'
import { describeError } from '../../lib/api/client'
import { api } from '../../lib/api/endpoints'
import { cn, formatDuration, formatUptime, formatUnixTime } from '../../lib/format'

type Vm = 'jit' | 'puc'

export function ControlConsole() {
  const queryClient = useQueryClient()
  const state = useStateQuery()
  const active = useActiveSaveQuery()
  const saves = useSavesQuery()
  const [vmOverride, setVmOverride] = useState<Vm | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  const running = state.data?.running ?? false
  const activeCluster = active.data ?? null
  const activeEntry = saves.data?.find((save) => save.cluster === activeCluster) ?? null
  const restartPending = running && activeCluster !== null && state.data?.cluster !== activeCluster
  const vm: Vm = vmOverride ?? (state.data?.vm === 'puc' ? 'puc' : 'jit')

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
      toast.success('已请求停止实例')
      await refreshAll()
    },
    onError: (error) => setActionError(describeError(error)),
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
          <Badge tone={running ? 'success' : 'neutral'}>
            <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
            {running ? 'running' : 'stopped'}
          </Badge>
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
          <div className="rounded-lg border border-warn/35 border-l-[3px] bg-surface px-3 py-2 text-sm text-ink">
            已应用 <span className="font-mono">{activeCluster}</span>，但当前实例仍在{' '}
            <span className="font-mono">{state.data?.cluster}</span> 上运行；需先停止再启动。
          </div>
        ) : null}

        <div className="flex flex-wrap items-center gap-3 rounded-lg border border-line bg-raised px-3 py-2.5">
          <span className="grid size-9 shrink-0 place-items-center rounded-lg border border-line bg-surface text-ink">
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
            {activeCluster === null && !active.isPending ? (
              <>
                <span className="text-xs text-warn-text">未选择存档</span>
                <Link
                  to="/saves"
                  className="inline-flex h-7 items-center gap-1.5 rounded-lg border border-line-strong bg-surface px-2.5 text-sm text-ink hover:bg-hover"
                >
                  去存档页
                  <ArrowRightIcon size={12} />
                </Link>
              </>
            ) : null}
            <Badge tone={running ? 'success' : 'neutral'}>
              {running ? `当前：${state.data?.cluster ?? '—'}` : '未运行'}
            </Badge>
          </div>
        </div>

        <div className="grid gap-2.5 md:grid-cols-2">
          <div className="flex flex-col gap-2.5 rounded-lg border border-line bg-surface p-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-semibold text-ink">启动</span>
              <SegmentedTabs
                ariaLabel="选择启动 VM"
                items={[
                  { value: 'jit', label: 'JIT' },
                  { value: 'puc', label: 'PUC' },
                ]}
                value={vm}
                onChange={(next) => setVmOverride(next as Vm)}
              />
            </div>
            <Button
              variant="primary"
              icon={<PlayIcon size={13} />}
              loading={start.isPending}
              disabled={!activeCluster || running || active.isPending}
              onClick={() => start.mutate(vm)}
            >
              {running ? '已在运行' : '启动实例'}
            </Button>
            <p className="text-xs text-faint">
              {vm === 'jit' ? '默认 LuaJIT；失败按 fail_safe 回退。' : '使用游戏自带 PUC Lua 5.1。'}
              {!activeCluster && !active.isPending ? ' 启动按钮已禁用：先应用存档。' : ''}
            </p>
          </div>

          <div className="flex flex-col gap-2.5 rounded-lg border border-line bg-surface p-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-semibold text-ink">停止</span>
              <span className="text-xs text-faint">SIGTERM → 超时 SIGKILL</span>
            </div>
            <Button
              variant="danger"
              icon={<StopIcon size={13} />}
              loading={stop.isPending}
              disabled={!running}
              onClick={() => stop.mutate()}
            >
              停止实例
            </Button>
            <div className="rounded border border-line bg-raised px-2 py-1.5 text-xs">
              <span className="text-faint">Last exit：</span>
              {state.data?.last_exit ? (
                <span className="font-mono text-ink">
                  {state.data.last_exit.shard} · {state.data.last_exit.reason} ·{' '}
                  {formatUnixTime(state.data.last_exit.at)} · code={state.data.last_exit.code ?? '—'}
                </span>
              ) : (
                <span className="text-faint">尚无</span>
              )}
            </div>
          </div>
        </div>

        <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
          <InfoCell icon={<ServerIcon size={13} />} label="Cluster" value={state.data?.cluster ?? '—'} />
          <InfoCell icon={<PowerIcon size={13} />} label="VM" value={state.data?.vm ?? '—'} />
          <InfoCell
            icon={<ClockIcon size={13} />}
            label="Uptime"
            value={running ? formatUptime(state.data?.uptime_s ?? 0) : '00:00:00'}
            hint={running ? formatDuration(state.data?.uptime_s ?? 0) : undefined}
          />
          <InfoCell
            icon={<TerminalIcon size={13} />}
            label="PIDs"
            value={
              Object.keys(state.data?.pids ?? {}).length > 0
                ? Object.entries(state.data?.pids ?? {})
                    .map(([name, pid]) => `${name}:${pid}`)
                    .join('  ')
                : '—'
            }
          />
        </div>
        {state.isPending ? <LoadingBlock label="读取实例状态…" /> : null}
      </div>
    </Card>
  )
}

function InfoCell({
  icon,
  label,
  value,
  hint,
}: {
  icon: ReactNode
  label: string
  value: string
  hint?: string
}) {
  return (
    <div className="min-w-0 rounded-lg border border-line bg-raised px-2.5 py-1.5">
      <div className="flex items-center gap-1 text-[11px] font-medium tracking-wide text-faint uppercase">
        {icon}
        {label}
      </div>
      <p className={cn('tnum mt-0.5 truncate font-mono text-xs text-ink')} title={value}>
        {value}
      </p>
      {hint ? <p className="text-[11px] text-faint">{hint}</p> : null}
    </div>
  )
}
