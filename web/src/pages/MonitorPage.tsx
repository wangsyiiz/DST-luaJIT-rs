import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useMediaQuery } from '../lib/useMediaQuery'
import {
  CartesianGrid,
  Legend,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts'
import { useMetricsQuery, useStateQuery } from '../app/queries'
import { useEffects } from '../app/effects'
import { useTheme } from '../app/theme-context'
import { CpuIcon, MemoryIcon, RefreshIcon } from '../components/icons'
import { Badge, StatusDot } from '../components/ui/Badge'
import { Button } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { ErrorBanner, ErrorState } from '../components/ui/State'
import { ControlConsole } from '../features/control/ControlConsole'
import MagicBento from '../components/rb/MagicBento/MagicBento'
import { ShardSelectionProvider } from '../features/control/ShardSelection'
import { LogsPanel } from '../features/monitor/LogsPanel'
import { RoleConsole } from '../features/monitor/RoleConsole'
import { describeError } from '../lib/api/client'
import type { MetricSample } from '../lib/api/types'
import { cn, formatNumber } from '../lib/format'

const WINDOW_SECONDS = 600
const CHART_COLORS = [
  'var(--chart-1)',
  'var(--chart-2)',
  'var(--chart-3)',
  'var(--chart-4)',
  'var(--chart-5)',
  'var(--chart-6)',
]

export function MonitorPage() {
  const state = useStateQuery()
  const metrics = useMetricsQuery(WINDOW_SECONDS)
  const wide = useMediaQuery('(min-width: 1400px)')
  const theme = useTheme()
  const effects = useEffects()
  const running = state.data?.running ?? false
  const dark =
    theme.mode === 'dark' ||
    (theme.mode === 'system' &&
      typeof window !== 'undefined' &&
      window.matchMedia('(prefers-color-scheme: dark)').matches)

  /**
   * 监控左栏高度：MagicBento 的行高由容器实际高度换算，图表行吃掉剩余空间，
   * 控制台固定一段（约等于其自然高度）。容器更矮时保留图表最小高度，
   * 由左栏自己的 overflow-y-auto 承担，绝不撑高整页。
   */
  const CONTROL_ROW = 328
  const leftRef = useRef<HTMLDivElement | null>(null)
  const [bento, setBento] = useState({ chart: 320, control: CONTROL_ROW })
  useLayoutEffect(() => {
    const element = leftRef.current
    if (!element) return undefined
    const measure = () => {
      const height = element.clientHeight
      if (!height) return
      const chart = Math.max(240, Math.round(height - CONTROL_ROW - 12))
      setBento((current) =>
        current.chart === chart && current.control === CONTROL_ROW
          ? current
          : { chart, control: CONTROL_ROW },
      )
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  if (state.error && !state.data) {
    return (
      <div className="flex h-full flex-col">
        <PageHeader eyebrow="Monitor" title="监控" description="CPU / RSS、启停与日志" />
        <div className="min-h-0 flex-1 p-4">
          <ErrorState message={describeError(state.error)} onRetry={() => void state.refetch()} />
        </div>
      </div>
    )
  }

  return (
    <ShardSelectionProvider>
      <div className="flex h-full flex-col">
      <PageHeader
        eyebrow="Monitor"
        title="监控"
        description="按 shard 的 CPU / RSS 折线、启停控制与日志。"
        actions={
          <>
            <Badge tone={running ? 'success' : 'neutral'}>
              <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
              {running ? 'running' : 'stopped'}
            </Badge>
            <Button
              size="sm"
              variant="secondary"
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

      <div className="min-h-0 flex-1 p-4">
        <div className="grid h-full min-h-0 grid-rows-[minmax(0,1fr)_minmax(0,1fr)] gap-3 min-[1200px]:grid-cols-[minmax(0,1.4fr)_minmax(340px,0.75fr)] min-[1200px]:grid-rows-1 min-[1400px]:grid-cols-[minmax(0,1.3fr)_minmax(320px,0.7fr)_minmax(200px,0.42fr)]">
          <div
            ref={leftRef}
            className="scroll-slim flex min-h-0 min-w-0 flex-col gap-3 overflow-y-auto pr-0.5"
          >
            {state.error ? (
              <ErrorBanner message={describeError(state.error)} onRetry={() => void state.refetch()} />
            ) : null}

            <MagicBento
              items={[
                {
                  id: 'cpu',
                  content: (
                    <ChartCard
                      id="chart-cpu"
                      enterIndex={0}
                      title="CPU"
                      subtitle="每个 shard 一条线；相对单核，100% = 一个核跑满"
                      icon={<CpuIcon size={15} />}
                      samples={metrics.data?.samples}
                      dataKey="cpu"
                      unit="%"
                      pending={metrics.isPending}
                      error={metrics.error ? describeError(metrics.error) : null}
                      onRetry={() => void metrics.refetch()}
                    />
                  ),
                  colSpan: 1,
                  rowSpan: 1,
                },
                {
                  id: 'rss',
                  content: (
                    <ChartCard
                      id="chart-rss"
                      enterIndex={1}
                      title="RSS"
                      subtitle="每个 shard 一条线；常驻内存"
                      icon={<MemoryIcon size={15} />}
                      samples={metrics.data?.samples}
                      dataKey="rss"
                      unit="MB"
                      pending={metrics.isPending}
                      error={metrics.error ? describeError(metrics.error) : null}
                      onRetry={() => void metrics.refetch()}
                    />
                  ),
                  colSpan: 1,
                  rowSpan: 1,
                },
                {
                  id: 'control',
                  content: <ControlConsole enterIndex={2} />,
                  colSpan: 2,
                  rowSpan: 1,
                },
              ]}
              columns={2}
              rowHeight={bento.chart}
              gap={12}
              radius={12}
              theme={dark ? 'dark' : 'light'}
              glowColor={dark ? '#dedede' : '#8f8f8f'}
              enableBorderGlow={effects.motionEnabled}
              enableSpotlight={effects.motionEnabled}
              spotlightRadius={260}
              enableStars={effects.motionEnabled}
              particleCount={18}
              enableTilt={false}
              enableMagnetism={false}
              clickEffect={false}
              intro={false}
              disableAnimations={!effects.motionEnabled}
              className="rb-magic-bento"
              style={{ gridTemplateRows: `${bento.chart}px ${bento.control}px` }}
            />
          </div>

          <div className="scroll-slim flex min-h-0 min-w-0 flex-col gap-3 overflow-y-auto">
            <div className="min-h-[240px] min-w-0 flex-1">
              <LogsPanel enterIndex={3} />
            </div>
            {wide ? null : (
              <div className="h-[200px] min-w-0 shrink-0">
                <RoleConsole enterIndex={4} />
              </div>
            )}
          </div>

          {wide ? (
            <div className="min-h-0 min-w-0">
              <RoleConsole enterIndex={4} />
            </div>
          ) : null}
        </div>
      </div>
      </div>
    </ShardSelectionProvider>
  )
}

type ChartPoint = Record<string, number | null>

function chartSeries(samples: MetricSample[]) {
  const names: string[] = []
  for (const sample of samples) {
    for (const shard of sample.shards ?? []) {
      if (!names.includes(shard.name)) names.push(shard.name)
    }
  }
  return names
}

function useChartData(samples: MetricSample[] | undefined, dataKey: 'cpu' | 'rss') {
  return useMemo(() => {
    const list = samples ?? []
    const series = chartSeries(list)
    if (series.length === 0) return { points: [] as ChartPoint[], series }
    const lastT = list[list.length - 1].t
    const points: ChartPoint[] = list.map((sample) => {
      const point: ChartPoint = { rel: sample.t - lastT }
      for (const name of series) {
        const shard = sample.shards?.find((item) => item.name === name)
        point[name] = shard
          ? dataKey === 'cpu'
            ? Math.round(shard.cpu_pct * 10) / 10
            : Math.round((shard.rss_kb / 1024) * 10) / 10
          : null
      }
      return point
    })
    return { points, series }
  }, [samples, dataKey])
}

function ChartCard({
  id,
  enterIndex,
  title,
  subtitle,
  icon,
  samples,
  dataKey,
  unit,
  pending,
  error,
  onRetry,
}: {
  id: string
  enterIndex: number
  title: string
  subtitle: string
  icon: ReactNode
  samples: MetricSample[] | undefined
  dataKey: 'cpu' | 'rss'
  unit: '%' | 'MB'
  pending: boolean
  error: string | null
  onRetry: () => void
}) {
  const { points, series } = useChartData(samples, dataKey)
  const list = samples ?? []
  const last = [...list].reverse().find((sample) => (sample.shards?.length ?? 0) > 0) ?? null
  const latest =
    series.length === 0 || last === null
      ? null
      : dataKey === 'cpu'
        ? last.cpu_pct
        : Math.round((last.rss_kb / 1024) * 10) / 10

  return (
    <Card glow={false} enterIndex={enterIndex} className="flex h-full min-h-0 flex-col overflow-hidden">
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
      <div id={id} className="relative min-h-0 flex-1 px-2 pt-2 pb-1">
        {error ? (
          <div className="p-2">
            <ErrorBanner message={error} onRetry={onRetry} />
          </div>
        ) : (
          <div className="relative h-full min-h-[120px]">
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={points} margin={{ top: 4, right: 12, bottom: 0, left: -8 }}>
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
                  formatter={(value, name) => [
                    value === null || value === undefined
                      ? '—'
                      : `${formatNumber(Number(value), 1)} ${unit}`,
                    String(name),
                  ]}
                />
                {series.length > 0 ? (
                  <Legend
                    verticalAlign="top"
                    align="right"
                    height={22}
                    iconType="plainline"
                    wrapperStyle={{ fontSize: 11, color: 'var(--text-muted)' }}
                  />
                ) : null}
                {series.map((name, index) => (
                  <Line
                    key={name}
                    type="monotone"
                    dataKey={name}
                    name={name}
                    stroke={CHART_COLORS[index % CHART_COLORS.length]}
                    strokeWidth={1.7}
                    dot={false}
                    connectNulls={false}
                    isAnimationActive={false}
                    activeDot={{ r: 3, stroke: 'var(--surface)', strokeWidth: 2 }}
                  />
                ))}
              </LineChart>
            </ResponsiveContainer>
            {series.length === 0 ? (
              <div className="pointer-events-none absolute inset-0 grid place-items-center">
                <span
                  className={cn(
                    'rounded-md border border-line bg-canvas/80 px-2.5 py-1 text-sm text-faint',
                    pending && 'animate-pulse-soft',
                  )}
                >
                  {pending ? '读取采样中…' : '暂无 shard 采样；启动实例后按 shard 显示折线'}
                </span>
              </div>
            ) : null}
          </div>
        )}
      </div>
    </Card>
  )
}
