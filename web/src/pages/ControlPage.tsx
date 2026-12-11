import { useState, type ReactNode } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router-dom'
import { useActiveSaveQuery, useSavesQuery, useStateQuery } from '../app/queries'
import {
  ArrowRightIcon,
  ClockIcon,
  PlayIcon,
  PowerIcon,
  ServerIcon,
  StopIcon,
  TerminalIcon,
} from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { EmptyState, ErrorBanner, ErrorState, LoadingBlock } from '../components/ui/State'
import { toast } from '../components/ui/toast'
import { api } from '../lib/api/endpoints'
import { describeError } from '../lib/api/client'
import { formatDuration, formatUptime, formatUnixTime } from '../lib/format'

type Vm = 'jit' | 'puc'

export function ControlPage() {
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
    onError: (error) => {
      setActionError(describeError(error))
    },
  })

  const stop = useMutation({
    mutationFn: () => api.stop({ graceful: true, timeout_s: 10 }),
    onSuccess: async () => {
      setActionError(null)
      toast.success('已请求停止实例')
      await refreshAll()
    },
    onError: (error) => {
      setActionError(describeError(error))
    },
  })

  if (state.error && !state.data) {
    return (
      <div className="flex h-full flex-col">
        <PageHeader eyebrow="Control" title="启停" description="启动 / 停止受控实例" />
        <div className="min-h-0 flex-1 p-4">
          <ErrorState message={describeError(state.error)} onRetry={() => void state.refetch()} />
        </div>
      </div>
    )
  }

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Control"
        title="启停"
        description="启动使用已应用的存档；同一时刻只允许一个受控实例。"
        actions={
          <Badge tone={running ? 'success' : 'neutral'}>
            <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
            {running ? 'running' : 'stopped'}
          </Badge>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-4xl flex-col gap-3">
          {actionError ? <ErrorBanner message={actionError} /> : null}
          {active.error ? (
            <ErrorBanner
              message={`读取已应用存档失败：${describeError(active.error)}`}
              onRetry={() => void active.refetch()}
            />
          ) : null}
          {restartPending ? (
            <div className="rounded-lg border border-warn/35 border-l-[3px] bg-surface px-3.5 py-2.5 text-base text-ink">
              已应用新存档 <span className="font-mono">{activeCluster}</span>，但当前实例仍在{' '}
              <span className="font-mono">{state.data?.cluster}</span> 上运行。
              需要先 <strong>停止</strong> 再 <strong>启动</strong> 才会生效。
            </div>
          ) : null}

          <Card className="overflow-hidden">
            <div className="flex flex-wrap items-center gap-5 px-4 py-5">
              <div className="flex min-w-0 items-center gap-3">
                <span className="grid size-10 shrink-0 place-items-center rounded-lg border border-line bg-raised text-ink">
                  <PowerIcon size={18} />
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
                      : '启动命令不带 cluster 参数时，后端只使用 active_cluster'}
                  </p>
                </div>
              </div>
              <div className="ml-auto flex flex-wrap items-center gap-2">
                {activeCluster === null && !active.isPending ? (
                  <>
                    <span className="text-sm text-warn-text">未选择存档</span>
                    <Link
                      to="/saves"
                      className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-surface px-3 text-sm text-ink hover:bg-hover"
                    >
                      去存档页选择
                      <ArrowRightIcon size={13} />
                    </Link>
                  </>
                ) : null}
                <Badge tone={running ? 'success' : 'neutral'}>
                  {running ? `当前：${state.data?.cluster ?? '—'}` : '当前未运行'}
                </Badge>
              </div>
            </div>
          </Card>

          <div className="grid gap-3 md:grid-cols-2">
            <Card className="overflow-hidden">
              <CardHeader title="启动" subtitle="可选择一个 VM；不带 cluster 参数" />
              <div className="flex flex-col gap-3 p-3.5">
                <div>
                  <p className="mb-1.5 text-sm font-medium text-ink">Lua VM</p>
                  <SegmentedTabs
                    ariaLabel="选择启动 VM"
                    items={[
                      { value: 'jit', label: 'JIT', badge: 'LuaJIT' },
                      { value: 'puc', label: 'PUC', badge: '5.1' },
                    ]}
                    value={vm}
                    onChange={(next) => setVmOverride(next as Vm)}
                  />
                  <p className="mt-1.5 text-sm text-faint">
                    {vm === 'jit'
                      ? '默认 LuaJIT；失败时按 fail_safe 回退。'
                      : '使用游戏自带的 PUC Lua 5.1。'}
                  </p>
                </div>
                <Button
                  variant="primary"
                  icon={<PlayIcon size={14} />}
                  loading={start.isPending}
                  disabled={!activeCluster || running || active.isPending}
                  onClick={() => start.mutate(vm)}
                >
                  {running ? '已在运行' : '启动实例'}
                </Button>
                {!activeCluster && !active.isPending ? (
                  <p className="text-sm text-faint">
                    启动按钮已禁用：请先在「存档」页应用一个 Cluster_* 存档。
                  </p>
                ) : null}
                {running ? (
                  <p className="text-sm text-faint">
                    已有实例在运行；重复启动会被后端拒绝（409）。
                  </p>
                ) : null}
              </div>
            </Card>

            <Card className="overflow-hidden">
              <CardHeader title="停止" subtitle="先 SIGTERM，超时后 SIGKILL" />
              <div className="flex flex-col gap-3 p-3.5">
                <Button
                  variant="danger"
                  icon={<StopIcon size={14} />}
                  loading={stop.isPending}
                  disabled={!running}
                  onClick={() => stop.mutate()}
                >
                  停止实例
                </Button>
                <div className="rounded-lg border border-line bg-raised px-3 py-2.5">
                  <div className="flex items-center gap-1.5 text-xs font-medium tracking-wide text-faint uppercase">
                    <TerminalIcon size={13} />
                    Last Exit
                  </div>
                  {state.data?.last_exit ? (
                    <>
                      <p className="mt-1 text-base text-ink">
                        {state.data.last_exit.shard} · {state.data.last_exit.reason}
                      </p>
                      <p className="mt-0.5 text-xs text-faint">
                        {formatUnixTime(state.data.last_exit.at)} · code=
                        {state.data.last_exit.code ?? '—'} · signal=
                        {state.data.last_exit.signal ?? '—'}
                      </p>
                    </>
                  ) : (
                    <p className="mt-1 text-sm text-faint">尚无退出记录</p>
                  )}
                </div>
              </div>
            </Card>
          </div>

          <Card className="overflow-hidden">
            <CardHeader
              title="当前实例"
              subtitle={activeEntry ? `存档：${activeEntry.cluster}` : '从 /api/state 读取'}
              aside={<Badge tone={running ? 'success' : 'neutral'}>{running ? 'running' : 'stopped'}</Badge>}
            />
            {state.isPending ? (
              <LoadingBlock label="读取实例状态…" />
            ) : (
              <div className="grid gap-3 p-3.5 sm:grid-cols-4">
                <InfoCell
                  icon={<ServerIcon size={13} />}
                  label="Cluster"
                  value={state.data?.cluster ?? '—'}
                />
                <InfoCell
                  icon={<PowerIcon size={13} />}
                  label="VM"
                  value={state.data?.vm ?? '—'}
                />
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
                          .map(([shard, pid]) => `${shard}:${pid}`)
                          .join('  ')
                      : '—'
                  }
                />
              </div>
            )}
          </Card>

          {state.data && Object.keys(state.data.pids).length === 0 && !running ? (
            <EmptyState
              icon={<StopIcon size={34} />}
              title="实例已停止"
              description="启动后会在这里看到各 shard 的 PID；监控页也会开始产生采样。"
            />
          ) : null}
        </div>
      </div>
    </div>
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
    <div className="min-w-0 rounded-lg border border-line bg-raised px-3 py-2">
      <div className="flex items-center gap-1.5 text-xs font-medium tracking-wide text-faint uppercase">
        {icon}
        {label}
      </div>
      <p className="tnum mt-1 truncate font-mono text-sm text-ink" title={value}>
        {value}
      </p>
      {hint ? <p className="mt-0.5 text-xs text-faint">{hint}</p> : null}
    </div>
  )
}
