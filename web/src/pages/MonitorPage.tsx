import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
  type ReactNode,
} from 'react'
import { createPortal } from 'react-dom'
import { useQuery } from '@tanstack/react-query'
import {
  CartesianGrid,
  DefaultTooltipContent,
  Line,
  LineChart,
  matchByDataKey,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
  type TooltipContentProps,
} from 'recharts'
import { useMetricsQuery, useStateQuery, useTickQuery } from '../app/queries'
import { useEffects } from '../app/effects'
import { useTheme } from '../app/theme-context'
import { ClockIcon, CpuIcon, MemoryIcon } from '../components/icons'
import { Card, CardHeader } from '../components/ui/Card'
import { PageHeader } from '../components/ui/PageHeader'
import { ErrorState } from '../components/ui/State'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { ControlConsole } from '../features/control/ControlConsole'
import { useShardSelection } from '../features/control/shard-selection-context'
import MagicBento from '../components/rb/MagicBento/MagicBento'
import { ShardSelectionProvider } from '../features/control/ShardSelection'
import { LogsPanel } from '../features/monitor/LogsPanel'
import { RoleConsole } from '../features/monitor/RoleConsole'
import { describeError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import type { MetricSample, TickSample } from '../lib/api/types'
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

/**
 * 折线数据更新补间：150ms ease-out。Recharts 的 Line 补间只插值折线顶点
 * （x/y）与入场长度，X 轴刻度、图例 DOM 与 tooltip 都不参与补间。
 * 不按点数降级：600 点窗口同样保留增长/位移过渡。
 */
const LINE_ANIMATION_MS = 150
const LINE_ANIMATION_EASING = 'ease-out'
/**
 * 采样是追加到末尾的时间序列：按 `t` 匹配旧点，窗口右移时已有点只移动 x，
 * 不会被默认的按索引匹配拉到相邻样本的 y（整线抖动/回落）。
 */
const LINE_ANIMATION_MATCH = matchByDataKey('t')

function useLineAnimation(pointCount: number) {
  const { motionEnabled } = useEffects()
  return {
    isAnimationActive: motionEnabled && pointCount > 1,
    animationDuration: LINE_ANIMATION_MS,
    animationEasing: LINE_ANIMATION_EASING,
  } as const
}

/**
 * Y 轴 domain 补间：目标 domain 变化时用 rAF 在 220ms 内从当前渲染值
 * 过渡到目标，刻度值按同样的 domain 均匀重算，所以标签跟着渐变。
 */
const AXIS_TWEEN_MS = 220
/** 图表重算成本随点数上升，domain 补间按 30fps 提交，肉眼仍是连续渐变。 */
const AXIS_TWEEN_FRAME_MS = 30

type AxisRange = [number, number]

function easeOutCubic(progress: number) {
  return 1 - (1 - progress) ** 3
}

function axisTicks(domain: AxisRange, count: number) {
  if (count <= 1) return [domain[0]]
  return Array.from(
    { length: count },
    (_, index) => domain[0] + ((domain[1] - domain[0]) * index) / (count - 1),
  )
}

function useTweenedAxis(
  targetDomain: AxisRange,
  targetTicks: number[],
) {
  const { motionEnabled } = useEffects()
  const targetLo = targetDomain[0]
  const targetHi = targetDomain[1]
  const tickCount = targetTicks.length
  const [domain, setDomain] = useState<AxisRange>(() => [targetLo, targetHi])
  const domainRef = useRef<AxisRange>(domain)
  const frameRef = useRef<number | null>(null)

  useEffect(() => {
    const from = domainRef.current
    if (!motionEnabled || (from[0] === targetLo && from[1] === targetHi)) {
      if (frameRef.current !== null) {
        cancelAnimationFrame(frameRef.current)
        frameRef.current = null
      }
      if (from[0] !== targetLo || from[1] !== targetHi) {
        const next: AxisRange = [targetLo, targetHi]
        domainRef.current = next
        setDomain(next)
      }
      return
    }

    const start = performance.now()
    let lastCommit = 0
    const step = (now: number) => {
      const progress = Math.min(1, (now - start) / AXIS_TWEEN_MS)
      const eased = easeOutCubic(progress)
      const next: AxisRange = [
        from[0] + (targetLo - from[0]) * eased,
        from[1] + (targetHi - from[1]) * eased,
      ]
      domainRef.current = next
      if (progress >= 1 || now - lastCommit >= AXIS_TWEEN_FRAME_MS) {
        lastCommit = now
        setDomain(next)
      }
      if (progress < 1) {
        frameRef.current = requestAnimationFrame(step)
      } else {
        frameRef.current = null
      }
    }
    frameRef.current = requestAnimationFrame(step)
    return () => {
      if (frameRef.current !== null) {
        cancelAnimationFrame(frameRef.current)
        frameRef.current = null
      }
    }
  }, [motionEnabled, targetLo, targetHi])

  const ticks = useMemo(() => axisTicks(domain, tickCount), [domain, tickCount])
  return { domain, ticks }
}

/**
 * 图表区两行（CPU/RSS / Tick）以 1080 高为设计基准：
 * 左栏高 872px，去掉 2×12px 行距后为 848px，前两行 322 / 198，控制卡行 328。
 * 用 fr 比例让大屏等比放大、矮屏按最小高度收缩，避免固定 px 行高把内容顶出栏外。
 */
const BENTO_ROWS = 'minmax(240px, 0.3797fr) minmax(180px, 0.2335fr)'

type ChartPointer = { x: number; y: number }

/**
 * Recharts 默认把 tooltip 画在图表容器内部，会被 Card/MagicBento 的
 * overflow-hidden 裁掉。这里用 portal 渲染到 body 并固定定位，按鼠标
 * 视口坐标翻转/夹紧，保证靠近图表四条边时也能完整显示。
 */
function ChartTooltip({
  active,
  payload,
  label,
  coordinate,
  anchorRef,
  pointerRef,
  contentStyle,
  itemStyle,
  labelStyle,
  labelFormatter,
  formatter,
  separator,
  itemSorter,
  wrapperClassName,
  labelClassName,
  accessibilityLayer,
}: TooltipContentProps & {
  anchorRef: RefObject<HTMLDivElement | null>
  pointerRef: RefObject<ChartPointer | null>
}) {
  const elementRef = useRef<HTMLDivElement | null>(null)

  useLayoutEffect(() => {
    const element = elementRef.current
    if (!element) return

    const anchor =
      pointerRef.current ??
      (() => {
      if (!coordinate || !anchorRef.current) return null
      const wrapper =
        anchorRef.current.querySelector('.recharts-wrapper') ?? anchorRef.current
      const rect = wrapper.getBoundingClientRect()
      return { x: rect.left + coordinate.x, y: rect.top + coordinate.y }
      })()
    if (anchor === null) return

    const rect = element.getBoundingClientRect()
    const MARGIN = 8
    const OFFSET = 14
    const viewportWidth = window.innerWidth
    const viewportHeight = window.innerHeight

    let left = anchor.x + OFFSET
    if (left + rect.width > viewportWidth - MARGIN) {
      left = anchor.x - OFFSET - rect.width
    }
    left = Math.max(MARGIN, Math.min(left, viewportWidth - MARGIN - rect.width))

    let top = anchor.y - rect.height / 2
    if (top < MARGIN) top = MARGIN
    if (top + rect.height > viewportHeight - MARGIN) {
      top = Math.max(MARGIN, viewportHeight - MARGIN - rect.height)
    }

    element.style.left = `${left}px`
    element.style.top = `${top}px`
  }, [active, payload, label, coordinate, anchorRef, pointerRef])

  if (!active || !payload || payload.length === 0) return null

  return createPortal(
    <div
      ref={elementRef}
      data-chart-tooltip=""
      style={{ position: 'fixed', left: 0, top: 0, zIndex: 50, pointerEvents: 'none' }}
    >
      <DefaultTooltipContent
        payload={payload}
        label={label}
        labelFormatter={labelFormatter}
        formatter={formatter}
        separator={separator}
        itemSorter={itemSorter}
        contentStyle={contentStyle}
        itemStyle={itemStyle}
        labelStyle={labelStyle}
        wrapperClassName={wrapperClassName}
        labelClassName={labelClassName}
        accessibilityLayer={accessibilityLayer}
      />
    </div>,
    document.body,
  )
}

export function MonitorPage() {
  const state = useStateQuery()
  const runId = state.data?.run_id ?? 0
  const metrics = useMetricsQuery(WINDOW_SECONDS, runId, state.data?.running ?? false)
  // React Query reports disabled queries as isPending with fetchStatus 'idle';
  // only surface the loading copy once the query actually starts fetching.
  const metricsPending = metrics.isPending && metrics.fetchStatus !== 'idle'
  const system = useQuery({
    queryKey: ['system'],
    queryFn: ({ signal }) => api.system(signal),
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    retry: false,
  })
  const theme = useTheme()
  const effects = useEffects()
  const dark =
    theme.mode === 'dark' ||
    (theme.mode === 'system' &&
      typeof window !== 'undefined' &&
      window.matchMedia('(prefers-color-scheme: dark)').matches)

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
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="monitor-grid scroll-slim grid h-full min-h-0 grid-cols-1 grid-rows-[minmax(240px,0.3797fr)_minmax(180px,0.2335fr)_172px_260px_minmax(240px,1fr)_minmax(200px,0.8fr)] gap-3 overflow-y-auto min-[1200px]:grid-cols-[minmax(120px,0.39fr)_minmax(0,0.91fr)_minmax(430px,0.75fr)] min-[1200px]:grid-rows-[minmax(240px,0.3797fr)_minmax(180px,0.2335fr)_minmax(248px,0.3868fr)] min-[1200px]:overflow-visible min-[1400px]:grid-cols-[minmax(120px,0.39fr)_minmax(0,0.91fr)_minmax(320px,0.7fr)_minmax(430px,0.45fr)]">
          <ToastOnChange
            message={state.error ? describeError(state.error) : null}
            onceKey="state"
          />

          <MagicBento
            items={[
              {
                id: 'cpu',
                content: (
                  <ChartCard
                    id="chart-cpu"
                    enterIndex={0}
                    title="CPU"
                    icon={<CpuIcon size={15} />}
                    samples={metrics.data?.samples}
                    cpuCount={system.data?.cpu_count}
                    dataKey="cpu"
                    unit="%"
                    pending={metricsPending}
                    error={metrics.error ? describeError(metrics.error) : null}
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
                    icon={<MemoryIcon size={15} />}
                    samples={metrics.data?.samples}
                    memTotalKb={system.data?.mem_total_kb}
                    dataKey="rss"
                    unit="MB"
                    pending={metricsPending}
                    error={metrics.error ? describeError(metrics.error) : null}
                  />
                ),
                colSpan: 1,
                rowSpan: 1,
              },
              {
                id: 'tick',
                content: <TickCard enterIndex={2} />,
                colSpan: 2,
                rowSpan: 1,
              },
            ]}
            columns={2}
            rowHeight={0}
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
            className="rb-magic-bento h-full min-h-0 min-w-0 [grid-area:charts]"
            style={
              {
                gridTemplateRows: BENTO_ROWS,
                // 图表卡自己带边框：去掉 MagicBento 内容层的内边距与外圈描边。
                '--mb-pad': '0px',
                '--mb-edge': 'transparent',
                '--mb-highlight': 'transparent',
              } as CSSProperties
            }
          />

          <LogsPanel enterIndex={3} className="[grid-area:logs]" />
          <RoleConsole enterIndex={4} className="[grid-area:roles]" />
          <ControlConsole
            enterIndex={5}
            saveCardClassName="[grid-area:save]"
            panelCardClassName="[grid-area:control]"
          />
        </div>
      </div>
      </div>
    </ShardSelectionProvider>
  )
}

type ChartPoint = { t: number } & Record<string, number | null>

type ChartSeries = {
  key: string
  label: string
  color: string
  shard: string
  core?: number
}

/** 固定 shard 顺序表：已知 shard 的颜色下标永远固定，其余按名字排序追加。 */
const SHARD_ORDER = ['Master', 'Caves']
const CORE_COLORS = CHART_COLORS

function shardColor(name: string, ordered: string[]) {
  const known = SHARD_ORDER.indexOf(name)
  const index = known >= 0 ? known : SHARD_ORDER.length + ordered.indexOf(name)
  return CHART_COLORS[Math.max(0, index) % CHART_COLORS.length]
}

function orderedShardNames(samples: MetricSample[]) {
  const names = new Set<string>()
  for (const sample of samples) {
    for (const shard of sample.shards ?? []) names.add(shard.name)
  }
  return [...names].sort((left, right) => {
    const li = SHARD_ORDER.indexOf(left)
    const ri = SHARD_ORDER.indexOf(right)
    if (li >= 0 && ri >= 0) return li - ri
    if (li >= 0) return -1
    if (ri >= 0) return 1
    return left.localeCompare(right)
  })
}

function formatClock(unixSec: number) {
  const date = new Date(unixSec * 1000)
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
}

function timeTicks(samples: Array<{ t: number }>) {
  if (samples.length === 0) return { domain: [0, 1], ticks: [] as number[] }
  const min = samples[0].t
  const max = samples[samples.length - 1].t
  const span = Math.max(0, max - min)
  const step = span <= 300 ? 60 : span <= 900 ? 300 : 600
  const ticks: number[] = []
  for (let t = Math.ceil(min / step) * step; t <= max; t += step) ticks.push(t)
  if (ticks.length < 2) ticks.push(min, max)
  const unique = [...new Set(ticks)].sort((left, right) => left - right)
  return { domain: min === max ? [min - 30, max + 30] : [min, max], ticks: unique }
}

function useChartData(samples: MetricSample[] | undefined, dataKey: 'cpu' | 'rss') {
  return useMemo(() => {
    const list = samples ?? []
    const shardNames = orderedShardNames(list)
    const hasCores = list.some((sample) =>
      (sample.shards ?? []).some((shard) => (shard.cores?.length ?? 0) > 0),
    )

    let series: ChartSeries[] = []
    if (dataKey === 'rss' || !hasCores) {
      series = shardNames.map((name) => ({
        key: name,
        label: name,
        color: shardColor(name, shardNames),
        shard: name,
      }))
    } else {
      for (const shardName of shardNames) {
        const cores = new Set<number>()
        for (const sample of list) {
          const shard = sample.shards?.find((item) => item.name === shardName)
          for (const core of shard?.cores ?? []) cores.add(core.core)
        }
        for (const core of [...cores].sort((left, right) => left - right)) {
          const key = shardNames.length > 1 ? `${shardName}:c${core}` : `c${core}`
          series.push({
            key,
            label: key,
            color: CORE_COLORS[core % CORE_COLORS.length],
            shard: shardName,
            core,
          })
        }
      }
    }

    const points: ChartPoint[] = list.map((sample) => {
      const point: ChartPoint = { t: sample.t }
      for (const item of series) {
        const shard = sample.shards?.find((entry) => entry.name === item.shard)
        if (!shard) {
          point[item.key] = null
        } else if (dataKey === 'rss') {
          point[item.key] = Math.round((shard.rss_kb / 1024) * 10) / 10
        } else if (item.core !== undefined) {
          const core = shard.cores?.find((entry) => entry.core === item.core)
          point[item.key] = core ? Math.round(core.cpu_pct * 10) / 10 : 0
        } else {
          point[item.key] = Math.round(shard.cpu_pct * 10) / 10
        }
      }
      return point
    })

    const { domain, ticks } = timeTicks(list)
    return { points, series, domain, ticks }
  }, [samples, dataKey])
}

const TICK_SERIES = [
  { key: 'p50', label: 'p50', color: 'var(--chart-1)' },
  { key: 'p95', label: 'p95', color: 'var(--chart-2)' },
  { key: 'p99', label: 'p99', color: 'var(--chart-3)' },
] as const

type TickChartPoint = { t: number; p50: number; p95: number; p99: number }

/** 0.1/0.2/0.5/1/2/5… 的固定步长档；按当前最大 p99 选档，不随单点浮动。 */
const TICK_STEPS = [0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000]

function tickYAxis(maxP99: number) {
  const target = Math.max(0.1, maxP99) / 4
  const step = TICK_STEPS.find((candidate) => candidate >= target) ?? TICK_STEPS.at(-1)!
  const upper = step * 4
  return {
    domain: [0, upper] as [number, number],
    ticks: [0, step, step * 2, step * 3, step * 4],
  }
}

function formatTickMs(value: number) {
  if (!Number.isFinite(value)) return '—'
  return Number.isInteger(value) ? String(value) : value.toFixed(1)
}

function TickCard({ enterIndex }: { enterIndex: number }) {
  const { activeShard } = useShardSelection()
  const state = useStateQuery()
  const chartRef = useRef<HTMLDivElement | null>(null)
  const pointerRef = useRef<ChartPointer | null>(null)
  const running = state.data?.running ?? false
  const probeOn = state.data?.tick_probe === true
  const tickActive = state.data?.tick_active === true
  const tick = useTickQuery(activeShard, running, probeOn && tickActive, state.data?.run_id ?? 0)
  const enabled = tick.data?.enabled === true
  // 只有本次运行真的在采样才画图；stop 后 tick_active 变 false，回到空态。
  const live = probeOn && tickActive && enabled
  const shardData = live
    ? (tick.data?.shards.find((item) => item.shard === activeShard) ?? tick.data?.shards[0] ?? null)
    : null
  const window = shardData?.window ?? null
  const totalN = shardData?.total?.n ?? null
  const points = useMemo<TickChartPoint[]>(() => {
    const series: TickSample[] = shardData?.series ?? []
    const window = shardData?.window ?? null
    const list: TickSample[] = series.length > 0 ? series : window ? [window] : []
    return list.map((sample) => ({
      t: sample.t,
      p50: sample.p50,
      p95: sample.p95,
      p99: sample.p99,
    }))
  }, [shardData])
  const yAxis = useMemo(
    () => tickYAxis(points.reduce((max, point) => Math.max(max, point.p99), 0)),
    [points],
  )
  const tweenedAxis = useTweenedAxis(yAxis.domain, yAxis.ticks)
  const { domain, ticks } = useMemo(() => timeTicks(points), [points])
  const [hidden, setHidden] = useState<Set<string>>(() => new Set())
  const visibleSeries = TICK_SERIES.filter((item) => !hidden.has(item.key))
  const lineAnimation = useLineAnimation(points.length)
  const toggleSeries = (key: string) =>
    setHidden((current) => {
      const next = new Set(current)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })

  // Disabled tick queries stay isPending=true with fetchStatus 'idle'; only
  // count them as loading once a fetch has actually started.
  const tickPending = tick.isPending && tick.fetchStatus !== 'idle'
  const pending = state.isPending || tickPending
  const empty = !live || activeShard === null || points.length === 0
  const emptyLabel = pending
    ? '读取采样中…'
    : !probeOn
      ? '探针未开启'
      : !tickActive
        ? '重启后开始采集'
        : activeShard === null
          ? 'shard: —'
          : '暂无数据'

  return (
    <Card glow={false} enterIndex={enterIndex} className="flex h-full min-h-0 flex-col overflow-hidden">
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <span className="text-faint">
              <ClockIcon size={15} />
            </span>
            Tick 耗时
          </span>
        }
        aside={
          <div className="flex h-5 items-center gap-1.5 whitespace-nowrap">
            <span className="tnum text-sm font-semibold text-ink">
              p99 {window === null ? '—' : formatNumber(window.p99, 3)} / avg{' '}
              {window === null ? '—' : formatNumber(window.avg, 2)}
            </span>
            <span className="text-xs font-normal text-faint">ms</span>
            <span className="text-xs text-faint">·</span>
            <span className="tnum text-xs text-faint">
              n {totalN === null ? '—' : formatNumber(totalN, 0)}
            </span>
          </div>
        }
      />
      <div id="chart-tick" className="relative min-h-0 flex-1 px-2 pt-2 pb-1">
        <ToastOnChange
          message={tick.error ? describeError(tick.error) : null}
          onceKey="tick"
        />
        <div className="flex h-full min-h-[100px] flex-col">
            {!empty ? (
              <div className="scroll-slim mb-1 flex max-h-10 flex-wrap justify-end gap-x-3 gap-y-1 overflow-y-auto pr-1 text-xs text-muted">
                {TICK_SERIES.map((item) => (
                  <button
                    key={item.key}
                    type="button"
                    onClick={() => toggleSeries(item.key)}
                    title={item.label}
                    className={cn(
                      'inline-flex items-center gap-1.5 whitespace-nowrap',
                      hidden.has(item.key) && 'opacity-40',
                    )}
                  >
                    <span
                      className="inline-block h-[2px] w-3 rounded-full"
                      style={{ background: item.color }}
                    />
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
            ) : null}
            <div
              ref={chartRef}
              className="relative min-h-0 flex-1"
              onMouseMove={(event) => {
                pointerRef.current = { x: event.clientX, y: event.clientY }
              }}
              onMouseLeave={() => {
                pointerRef.current = null
              }}
            >
              {empty ? (
                <div className="pointer-events-none absolute inset-0 grid place-items-center">
                  <span
                    className={cn(
                      'rounded-md border border-line bg-canvas/80 px-2.5 py-1 text-sm text-faint',
                      pending && 'animate-pulse-soft',
                    )}
                  >
                    {emptyLabel}
                  </span>
                </div>
              ) : (
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart data={points} margin={{ top: 4, right: 12, bottom: 0, left: -8 }}>
                    <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                    <XAxis
                      dataKey="t"
                      type="number"
                      domain={domain}
                      ticks={ticks}
                      tickFormatter={(value: number) => formatClock(value)}
                      stroke="var(--text-faint)"
                      tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                      tickLine={false}
                      axisLine={{ stroke: 'var(--border)' }}
                    />
                    <YAxis
                      domain={tweenedAxis.domain}
                      ticks={tweenedAxis.ticks}
                      interval={0}
                      tickFormatter={(value: number) => formatTickMs(value)}
                      stroke="var(--text-faint)"
                      tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                      tickLine={false}
                      axisLine={false}
                      width={42}
                    />
                    <Tooltip
                      cursor={{ stroke: 'var(--border-strong)', strokeDasharray: '3 3' }}
                      content={(props) => (
                        <ChartTooltip
                          {...props}
                          anchorRef={chartRef}
                          pointerRef={pointerRef}
                        />
                      )}
                      contentStyle={{
                        background: 'var(--surface)',
                        border: '1px solid var(--border)',
                        borderRadius: 8,
                        fontSize: 12,
                        color: 'var(--text)',
                      }}
                      labelFormatter={(value) => formatClock(Number(value))}
                      formatter={(value, name) => [
                        value === null || value === undefined
                          ? '—'
                          : `${formatNumber(Number(value), 3)} ms`,
                        String(name),
                      ]}
                    />
                    {visibleSeries.map((item) => (
                      <Line
                        key={item.key}
                        type="monotone"
                        dataKey={item.key}
                        name={item.label}
                        stroke={item.color}
                        strokeWidth={1.7}
                        dot={points.length === 1 ? { r: 3, strokeWidth: 0, fill: item.color } : false}
                        connectNulls={false}
                        {...lineAnimation}
                        animationMatchBy={LINE_ANIMATION_MATCH}
                        animateNewValues={false}
                        activeDot={{ r: 3, stroke: 'var(--surface)', strokeWidth: 2 }}
                      />
                    ))}
                  </LineChart>
                </ResponsiveContainer>
              )}
            </div>
        </div>
      </div>
    </Card>
  )
}

function ChartCard({
  id,
  enterIndex,
  title,
  subtitle,
  icon,
  samples,
  memTotalKb,
  cpuCount,
  dataKey,
  unit,
  pending,
  error,
}: {
  id: string
  enterIndex: number
  title: string
  subtitle?: string
  icon: ReactNode
  samples: MetricSample[] | undefined
  memTotalKb?: number
  cpuCount?: number
  dataKey: 'cpu' | 'rss'
  unit: '%' | 'MB'
  pending: boolean
  error: string | null
}) {
  const { points, series, domain, ticks } = useChartData(samples, dataKey)
  const chartRef = useRef<HTMLDivElement | null>(null)
  const pointerRef = useRef<ChartPointer | null>(null)
  const yAxis = useMemo(() => {
    if (dataKey === 'cpu') {
      return { domain: [0, 100] as [number, number], ticks: [0, 25, 50, 75, 100] }
    }
    if (memTotalKb && memTotalKb > 0) {
      const totalMb = Math.round(memTotalKb / 1024)
      const step = Math.max(512, Math.ceil(totalMb / 8 / 512) * 512)
      const rssTicks: number[] = []
      for (let value = 0; value <= totalMb; value += step) rssTicks.push(value)
      return { domain: [0, totalMb] as [number, number], ticks: rssTicks }
    }
    let max = 0
    for (const point of points) {
      for (const item of series) {
        const value = point[item.key]
        if (typeof value === 'number') max = Math.max(max, value)
      }
    }
    const upper = Math.max(1024, Math.ceil(max / 512) * 512)
    const rssTicks: number[] = []
    for (let value = 0; value <= upper; value += 512) rssTicks.push(value)
    return { domain: [0, upper] as [number, number], ticks: rssTicks }
  }, [points, series, dataKey, memTotalKb])
  const tweenedAxis = useTweenedAxis(yAxis.domain, yAxis.ticks)
  const [hidden, setHidden] = useState<Set<string>>(() => new Set())
  const visibleSeries = series.filter((item) => !hidden.has(item.key))
  const lineAnimation = useLineAnimation(points.length)
  const toggleSeries = (key: string) =>
    setHidden((current) => {
      const next = new Set(current)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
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
          dataKey === 'rss' && memTotalKb && memTotalKb > 0 && latest !== null ? (
            <div className="flex h-5 items-center gap-2">
              <div className="h-1.5 w-16 overflow-hidden rounded-full bg-hover/70">
                <div
                  className="h-full rounded-full bg-accent"
                  style={{ width: `${Math.min(100, Math.max(0, ((latest * 1024) / memTotalKb) * 100))}%` }}
                />
              </div>
              <span className="tnum text-xs font-semibold text-ink">
                {formatNumber(latest, 0)}
                <span className="ml-1 font-normal text-faint">
                  MB / {formatNumber(memTotalKb / 1024 / 1024, 1)} GB
                </span>
              </span>
            </div>
          ) : (
            <span className="tnum text-lg font-semibold text-ink">
              {latest === null ? '—' : formatNumber(latest, 1)}
              <span className="ml-1 text-xs font-normal text-faint">{unit}</span>
            </span>
          )
        }
      />
      <div id={id} className="relative min-h-0 flex-1 px-2 pt-2 pb-1">
        <ToastOnChange message={error} onceKey="metrics" />
        <div className="flex h-full min-h-[120px] flex-col">
            {series.length > 0 ? (
              <div className="scroll-slim mb-1 flex max-h-10 flex-wrap justify-end gap-x-3 gap-y-1 overflow-y-auto pr-1 text-xs text-muted">
                {dataKey === 'cpu' && cpuCount ? (
                  <span className="mr-auto text-faint">
                    {series.length} / {cpuCount} 核
                  </span>
                ) : null}
                {series.map((item) => (
                  <button
                    key={item.key}
                    type="button"
                    onClick={() => toggleSeries(item.key)}
                    title={item.label}
                    className={cn(
                      'inline-flex items-center gap-1.5 whitespace-nowrap',
                      hidden.has(item.key) && 'opacity-40',
                    )}
                  >
                    <span
                      className="inline-block h-[2px] w-3 rounded-full"
                      style={{ background: item.color }}
                    />
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
            ) : null}
            <div
              ref={chartRef}
              className="relative min-h-0 flex-1"
              onMouseMove={(event) => {
                pointerRef.current = { x: event.clientX, y: event.clientY }
              }}
              onMouseLeave={() => {
                pointerRef.current = null
              }}
            >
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
              ) : (
                <ResponsiveContainer width="100%" height="100%">
                  <LineChart data={points} margin={{ top: 4, right: 12, bottom: 0, left: -8 }}>
                <CartesianGrid stroke="var(--border)" strokeDasharray="3 3" vertical={false} />
                <XAxis
                  dataKey="t"
                  type="number"
                  domain={domain}
                  ticks={ticks}
                  tickFormatter={(value: number) => formatClock(value)}
                  stroke="var(--text-faint)"
                  tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                  tickLine={false}
                  axisLine={{ stroke: 'var(--border)' }}
                />
                <YAxis
                  domain={tweenedAxis.domain}
                  ticks={tweenedAxis.ticks}
                  interval={0}
                  tickFormatter={(value: number) => `${Math.round(value)}`}
                  stroke="var(--text-faint)"
                  tick={{ fill: 'var(--text-faint)', fontSize: 11 }}
                  tickLine={false}
                  axisLine={false}
                  width={42}
                />
                <Tooltip
                  cursor={{ stroke: 'var(--border-strong)', strokeDasharray: '3 3' }}
                  content={(props) => (
                    <ChartTooltip {...props} anchorRef={chartRef} pointerRef={pointerRef} />
                  )}
                  contentStyle={{
                    background: 'var(--surface)',
                    border: '1px solid var(--border)',
                    borderRadius: 8,
                    fontSize: 12,
                    color: 'var(--text)',
                  }}
                  labelFormatter={(value) => formatClock(Number(value))}
                  formatter={(value, name) => [
                    value === null || value === undefined
                      ? '—'
                      : `${formatNumber(Number(value), 1)} ${unit}`,
                    String(name),
                  ]}
                />
                {visibleSeries.map((item) => (
                  <Line
                    key={item.key}
                    type="monotone"
                    dataKey={item.key}
                    name={item.label}
                    stroke={item.color}
                    strokeWidth={1.7}
                    dot={false}
                    connectNulls={false}
                    {...lineAnimation}
                    animationMatchBy={LINE_ANIMATION_MATCH}
                    animateNewValues={false}
                    activeDot={{ r: 3, stroke: 'var(--surface)', strokeWidth: 2 }}
                  />
                ))}
                  </LineChart>
                </ResponsiveContainer>
              )}
            </div>
        </div>
      </div>
    </Card>
  )
}
