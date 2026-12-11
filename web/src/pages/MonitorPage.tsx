import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import {
  Area,
  AreaChart,
  CartesianGrid,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import { useMetricsQuery, useSavesQuery, useStateQuery, useActiveSaveQuery, shardNames, useLogsQuery } from '../app/queries'
import {
  ClockIcon,
  CpuIcon,
  MemoryIcon,
  RefreshIcon,
  ServerIcon,
  TerminalIcon,
} from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { SegmentedTabs } from '../components/ui/SegmentedTabs'
import { EmptyState, ErrorBanner, ErrorState, SkeletonRows } from '../components/ui/State'
import { Toggle } from '../components/ui/Field'
import { describeError } from '../lib/api/client'
import type { MetricSample } from '../lib/api/types'
import { cn, formatDuration, formatNumber, formatUnixTime } from '../lib/format'

const WINDOW_SECONDS = 600

export function MonitorPage() {
  const state = useStateQuery()
  const metrics = useMetricsQuery(WINDOW_SECONDS)
  const saves = useSavesQuery()
  const active = useActiveSaveQuery()

  const activeCluster = active.data ?? null
  const shards = useMemo(
    () => shardNames(saves.data, state.data?.pids, activeCluster),
    [saves.data, state.data?.pids, activeCluster],
  )
  const [selectedShard, setSelectedShard] = useState<string | null>(null)
  const shard = selectedShard && shards.includes(selectedShard) ? selectedShard : (shards[0] ?? null)
  const logs = useLogsQuery(shard)

  if (state.error && !state.data) {
    return (
      <div className="flex h-full flex-col">
        <PageHeader eyebrow="Monitor" title="监控" description="实例状态、CPU / RSS 与最近日志" />
        <div className="min-h-0 flex-1 p-4">
          <ErrorState message={describeError(state.error)} onRetry={() => void state.refetch()} />
        </div>
      </div>
    )
  }

  const running = state.data?.running ?? false

  return (
    <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Monitor"
        title="监控"
        description="实例状态、CPU / RSS 与最近日志；状态与指标每秒刷新。"
        actions={
          <>
            <Badge tone={running ? 'success' : 'neutral'}>
              <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
              {running ? 'running' : 'stopped'}
            </Badge>
            <Button
              size="sm"
              variant="ghost"
              loading={state.isFetching}
              icon={<RefreshIcon size={13} />}
              onClick={() => {
                void state.refetch()
                void metrics.refetch()
              }}
            >
              刷新
            </Button>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-[1500px] flex-col gap-3">
          {state.error ? (
            <ErrorBanner message={describeError(state.error)} onRetry={() => void state.refetch()} />
          ) : null}

          <div className="grid gap-2.5 sm:grid-cols-2 xl:grid-cols-5">
            <StatCard
              label="实例状态"
              value={running ? 'running' : 'stopped'}
              sub={running ? '受控实例存活' : '没有存活的 shard'}
              icon={<StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />}
              tone={running ? 'success' : 'neutral'}
            />
            <StatCard
              label="Active Cluster"
              value={activeCluster ?? '未选择'}
              sub={state.data?.cluster && state.data.cluster !== activeCluster ? `运行中：${state.data.cluster}` : 'console.json 中已应用'}
              icon={<ServerIcon size={15} />}
            />
            <StatCard
              label="VM"
              value={state.data?.vm ?? '—'}
              sub={state.data?.vm === 'puc' ? '游戏自带 PUC 5.1' : 'LuaJIT'}
              icon={<CpuIcon size={15} />}
            />
            <StatCard
              label="Uptime"
              value={state.data ? formatDuration(state.data.uptime_s) : '—'}
              sub={running ? '当前实例运行时长' : '停止后归零'}
              icon={<ClockIcon size={15} />}
            />
            <StatCard
              label="Last Exit"
              value={state.data?.last_exit ? `${state.data.last_exit.shard} · ${state.data.last_exit.reason}` : '尚无'}
              sub={
                state.data?.last_exit
                  ? `${formatUnixTime(state.data.last_exit.at)} · code=${state.data.last_exit.code ?? '—'}`
                  : '本次 serve 尚未记录退出'
              }
              icon={<TerminalIcon size={15} />}
            />
          </div>

          <div className="grid gap-3 xl:grid-cols-2">
            <ChartCard
              id="chart-cpu"
              title="CPU"
              subtitle="相对单核；100% = 一个核跑满"
              icon={<CpuIcon size={15} />}
              samples={metrics.data?.samples}
              dataKey="cpu"
              unit="%"
              tone="cpu"
              pending={metrics.isPending}
              error={metrics.error ? describeError(metrics.error) : null}
              onRetry={() => void metrics.refetch()}
            />
            <ChartCard
              id="chart-rss"
              title="RSS"
              subtitle="所有 shard 的常驻内存求和"
              icon={<MemoryIcon size={15} />}
              samples={metrics.data?.samples}
              dataKey="rss"
              unit="MB"
              tone="rss"
              pending={metrics.isPending}
              error={metrics.error ? describeError(metrics.error) : null}
              onRetry={() => void metrics.refetch()}
            />
          </div>

          <LogsCard
            shards={shards}
            shard={shard}
            onShard={setSelectedShard}
            lines={logs.data?.lines ?? []}
            pending={logs.isPending}
            error={logs.error ? describeError(logs.error) : null}
            onRetry={() => void logs.refetch()}
          />
        </div>
      </div>
    </div>
  )
}

function StatCard({
  label,
  value,
  sub,
  icon,
  tone = 'neutral',
}: {
  label: string
  value: string
  sub: string
  icon: ReactNode
  tone?: 'neutral' | 'success'
}) {
  return (
    <Card className="px-3.5 py-3">
      <div className="flex items-center gap-1.5 text-xs font-medium tracking-wide text-faint uppercase">
        <span className={cn(tone === 'success' ? 'text-success-text' : 'text-faint')}>{icon}</span>
        {label}
      </div>
      <p className="mt-1.5 truncate text-lg font-semibold tracking-tight text-ink" title={value}>
        {value}
      </p>
      <p className="mt-0.5 truncate text-xs text-faint" title={sub}>
        {sub}
      </p>
    </Card>
  )
}

type ChartPoint = { rel: number; cpu: number; rss: number }

function useChartPoints(samples: MetricSample[] | undefined): ChartPoint[] {
  return useMemo(() => {
    const list = samples ?? []
    if (list.length === 0) return []
    const lastT = list[list.length - 1].t
    return list.map((sample) => ({
      rel: sample.t - lastT,
      cpu: Math.round(sample.cpu_pct * 10) / 10,
      rss: Math.round((sample.rss_kb / 1024) * 10) / 10,
    }))
  }, [samples])
}

function ChartCard({
  id,
  title,
  subtitle,
  icon,
  samples,
  dataKey,
  unit,
  tone,
  pending,
  error,
  onRetry,
}: {
  id: string
  title: string
  subtitle: string
  icon: ReactNode
  samples: MetricSample[] | undefined
  dataKey: 'cpu' | 'rss'
  unit: '%' | 'MB'
  tone: 'cpu' | 'rss'
  pending: boolean
  error: string | null
  onRetry: () => void
}) {
  const points = useChartPoints(samples)
  const latest = points.length > 0 ? points[points.length - 1][dataKey] : null
  const gradientId = `fill-${tone}`

  return (
    <Card className="overflow-hidden">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <span className="text-faint">{icon}</span>
            {title}
          </span>
        }
        subtitle={subtitle}
        aside={
          <span className="tnum text-lg font-semibold text-ink">
            {latest === null ? '—' : formatNumber(latest, 1)}
            <span className="ml-1 text-xs font-normal text-faint">{unit}</span>
          </span>
        }
      />
      <div id={id} className="relative h-[220px] px-2 pt-2 pb-1">
        {error ? (
          <div className="p-2">
            <ErrorBanner message={error} onRetry={onRetry} />
          </div>
        ) : (
          <div className="relative h-full">
            <ResponsiveContainer width="100%" height="100%">
              <AreaChart data={points} margin={{ top: 8, right: 12, bottom: 0, left: -8 }}>
                <defs>
                  <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor="var(--accent)" stopOpacity={0.26} />
                    <stop offset="100%" stopColor="var(--accent)" stopOpacity={0.01} />
                  </linearGradient>
                </defs>
                <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                <XAxis
                  dataKey="rel"
                  type="number"
                  domain={[-WINDOW_SECONDS, 0]}
                  ticks={[-600, -450, -300, -150, 0]}
                  tickFormatter={(value: number) => (value === 0 ? 'now' : `${value}s`)}
                  stroke="var(--text-faint)"
                  tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                  tickLine={false}
                  axisLine={{ stroke: 'var(--border)' }}
                />
                <YAxis
                  domain={dataKey === 'cpu' ? [0, 'dataMax + 20'] : [0, 'dataMax + 64']}
                  tickFormatter={(value: number) => `${Math.round(value)}`}
                  stroke="var(--text-faint)"
                  tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                  tickLine={false}
                  axisLine={false}
                  width={42}
                />
                <Tooltip
                  cursor={{ stroke: 'var(--border-strong)', strokeDasharray: '3 3' }}
                  contentStyle={{
                    background: 'var(--surface)',
                    border: '1px solid var(--border)',
                    borderRadius: 8,
                    fontSize: 12,
                    color: 'var(--text)',
                  }}
                  labelFormatter={(value) => `相对 ${value}s`}
                  formatter={(value) => [
                    `${formatNumber(Number(value), 1)} ${unit}`,
                    dataKey === 'cpu' ? 'CPU' : 'RSS',
                  ]}
                />
                <Area
                  type="monotone"
                  dataKey={dataKey}
                  stroke="var(--accent)"
                  strokeWidth={1.6}
                  fill={`url(#${gradientId})`}
                  dot={false}
                  activeDot={{ r: 3, stroke: 'var(--surface)', strokeWidth: 2 }}
                  isAnimationActive={false}
                />
              </AreaChart>
            </ResponsiveContainer>
            {points.length === 0 ? (
              <div className="pointer-events-none absolute inset-0 grid place-items-center">
                <span className={cn('rounded-md border border-line bg-surface/90 px-2.5 py-1 text-sm text-faint', pending && 'animate-pulse-soft')}>
                  {pending ? '读取采样中…' : '暂无采样；启动实例后每秒产生一个点'}
                </span>
              </div>
            ) : null}
          </div>
        )}
      </div>
    </Card>
  )
}

const LEVEL_CLASS: Record<string, string> = {
  ERROR: 'text-danger-text',
  WARN: 'text-warn-text',
  INFO: 'text-ink',
  DEBUG: 'text-faint',
  TRACE: 'text-faint',
}

function LogsCard({
  shards,
  shard,
  onShard,
  lines,
  pending,
  error,
  onRetry,
}: {
  shards: string[]
  shard: string | null
  onShard: (next: string) => void
  lines: string[]
  pending: boolean
  error: string | null
  onRetry: () => void
}) {
  const [follow, setFollow] = useState(true)
  const bodyRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!follow) return
    const element = bodyRef.current
    if (element) element.scrollTop = element.scrollHeight
  }, [lines, follow, shard])

  return (
    <Card className="overflow-hidden">
      <CardHeader
        title="最近日志"
        subtitle="最近 200 行 · 按 shard 切换 · 2s 刷新"
        aside={
          <>
            {shards.length > 0 ? (
              <SegmentedTabs
                ariaLabel="选择 shard"
                items={shards.map((name) => ({ value: name, label: name }))}
                value={shard ?? shards[0]}
                onChange={onShard}
              />
            ) : null}
            <label className="flex items-center gap-1.5 text-xs text-muted">
              <Toggle checked={follow} onChange={setFollow} label="自动跟随最新日志" />
              跟随
            </label>
            <IconButton label="刷新日志" onClick={onRetry}>
              <RefreshIcon size={14} />
            </IconButton>
          </>
        }
      />
      <div
        ref={bodyRef}
        className="scroll-slim h-[300px] overflow-auto bg-raised font-mono text-xs leading-[1.75]"
      >
        {shards.length === 0 ? (
          <EmptyState
            icon={<TerminalIcon size={36} />}
            title="还没有可用的 shard"
            description="先在「存档」页应用一个存档；启动实例后这里会显示各 shard 的日志。"
          />
        ) : error ? (
          <div className="p-3">
            <ErrorBanner message={error} onRetry={onRetry} />
          </div>
        ) : pending ? (
          <SkeletonRows rows={6} />
        ) : lines.length === 0 ? (
          <div className="grid h-full place-items-center text-sm text-faint">
            日志文件还不存在；启动实例后会自动生成。
          </div>
        ) : (
          <div className="min-w-max py-1.5">
            {lines.map((line, index) => {
              const match = line.match(/\b(ERROR|WARN|INFO|DEBUG|TRACE)\b/)
              const level = match?.[1] ?? ''
              return (
                <div key={`${index}-${line.slice(0, 24)}`} className="flex gap-3 px-3 hover:bg-hover/60">
                  <span className="w-9 shrink-0 text-right text-faint select-none">{index + 1}</span>
                  <span className={cn('whitespace-pre', LEVEL_CLASS[level] ?? 'text-muted')}>{line}</span>
                </div>
              )
            })}
          </div>
        )}
      </div>
    </Card>
  )
}
