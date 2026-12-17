import { memo, useEffect, useMemo, useRef, useState } from 'react'
import { useLogsQuery, useStructuredLogsQuery, useStateQuery } from '../../app/queries'
import { RefreshIcon, TerminalIcon } from '../../components/icons'
import { Badge } from '../../components/ui/Badge'
import { IconButton } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { Toggle } from '../../components/ui/Field'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { EmptyState, SkeletonRows } from '../../components/ui/State'
import { Spinner } from '../../components/ui/Spinner'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { describeError } from '../../lib/api/client'
import { cn } from '../../lib/format'
import { CommandBar } from './CommandBar'
import { formatLogLine, type ParsedLogLine } from './logFormat'
import { StructuredLogs } from './StructuredLogs'
import { useVirtualLogRows } from './useVirtualLog'
import { useShardSelection } from '../control/shard-selection-context'
import { useEffects } from '../../app/effects'

type LogView = 'structured' | 'raw'

const LEVEL_TONE: Record<string, string> = {
  ERROR: 'border-danger/30 bg-danger/10 text-danger-text',
  FATAL: 'border-danger/30 bg-danger/10 text-danger-text',
  CRITICAL: 'border-danger/30 bg-danger/10 text-danger-text',
  WARN: 'border-warn/30 bg-warn/10 text-warn-text',
  INFO: 'border-line bg-transparent text-muted',
  DEBUG: 'border-line bg-transparent text-faint',
  TRACE: 'border-line bg-transparent text-faint',
}

/** 一次刷新最多补间多少条新行；整屏重放（例如日志被截断）时直接跳过。 */
const MAX_ANIMATED_APPEND = 30
/** 判定“贴底”的像素容差：只有原本在底部时才自动跟随新日志。 */
const AUTO_FOLLOW_BOTTOM_EPSILON = 4
/** 稳定的空数组：放在模块层，避免未取到数据时每次 render 都生成新引用。 */
const EMPTY_LINES: string[] = []

function isAtBottom(element: HTMLDivElement): boolean {
  return (
    element.scrollHeight - element.scrollTop - element.clientHeight <= AUTO_FOLLOW_BOTTOM_EPSILON
  )
}

/** 上一份日志尾部与本次日志头部的重叠长度，只有其余尾部才是本次新增行。 */
function appendStart(previous: string[], next: string[]): number {
  const max = Math.min(previous.length, next.length)
  for (let overlap = max; overlap > 0; overlap -= 1) {
    const offset = previous.length - overlap
    let matched = true
    for (let index = 0; index < overlap; index += 1) {
      if (previous[offset + index] !== next[index]) {
        matched = false
        break
      }
    }
    if (matched) return overlap
  }
  return 0
}

/** 稳定行 key：内容相同的历史行在窗口滚动时不会被整批重建。 */
function lineKeys(lines: string[]): string[] {
  const seen = new Map<string, number>()
  return lines.map((line) => {
    const occurrence = (seen.get(line) ?? 0) + 1
    seen.set(line, occurrence)
    return `${occurrence}\u0000${line}`
  })
}

export function LogsPanel({
  enterIndex = 0,
  className,
}: {
  enterIndex?: number
  className?: string
}) {
  const {
    shards: allShards,
    selected: selectedShards,
    activeShard: selectedViewShard,
    setActiveShard,
    activeCluster,
    loading,
  } = useShardSelection()
  const shards = allShards.filter((item) => selectedShards.includes(item.name))
  const state = useStateQuery()
  const shard = shards.some((item) => item.name === selectedViewShard)
    ? selectedViewShard
    : (shards[0]?.name ?? null)
  const [view, setView] = useState<LogView>('structured')
  const logs = useLogsQuery(shard, 200, view === 'raw')
  const structured = useStructuredLogsQuery(shard, view === 'structured')
  const effects = useEffects()
  const [follow, setFollow] = useState(true)
  const bodyRef = useRef<HTMLDivElement | null>(null)
  const logsRefreshRef = useRef(false)
  const [logsRefreshing, setLogsRefreshing] = useState(false)
  const atBottomRef = useRef(true)

  async function requestLogsRefresh() {
    if (logsRefreshRef.current || shard === null) return
    logsRefreshRef.current = true
    setLogsRefreshing(true)
    try {
      if (view === 'structured') await structured.refetch()
      else await logs.refetch()
    } catch {
      // 查询错误由 ToastOnChange 呈现。
    } finally {
      logsRefreshRef.current = false
      setLogsRefreshing(false)
    }
  }

  useEffect(() => {
    const element = bodyRef.current
    if (!element) return
    const onScroll = () => {
      atBottomRef.current = isAtBottom(element)
    }
    element.addEventListener('scroll', onScroll, { passive: true })
    return () => element.removeEventListener('scroll', onScroll)
  }, [])

  useEffect(() => {
    const element = bodyRef.current
    if (!element) return
    if (!follow) {
      // 关闭跟随时不滚动，但记录当前是否贴底，供重新打开时判定。
      atBottomRef.current = isAtBottom(element)
      return
    }
    if (!atBottomRef.current) return
    element.scrollTop = element.scrollHeight
    atBottomRef.current = true
  }, [view, logs.data?.lines, structured.data, follow, shard])

  const activeShard = shards.find((item) => item.name === shard) ?? null
  const activeError = view === 'structured' ? structured.error : logs.error
  const activePath = view === 'structured' ? structured.data?.path : logs.data?.path
  const tabItems = shards.map((item) => {
    const running = item.channel_ready || Boolean(state.data?.pids[item.name])
    return {
      value: item.name,
      label: item.name,
      badge: item.is_master ? 'master' : 'shard',
      dot: running ? ('success' as const) : ('neutral' as const),
      pulse: running,
    }
  })
  const lines = logs.data?.lines ?? EMPTY_LINES
  // 派生「本次新增行」的起点：同 shard 追加时用前后缀重叠计算；首次加载、
  // 切换 shard、整段替换都不补间，避免历史行或 200 行刷新逐行动画。
  const [logWindow, setLogWindow] = useState<{
    shard: string | null
    lines: string[]
    appendFrom: number
  }>(() => ({ shard, lines, appendFrom: lines.length }))
  if (logWindow.shard !== shard || logWindow.lines !== lines) {
    const sameShard = logWindow.shard === shard
    const firstLoad = logWindow.lines.length === 0
    const tail = sameShard && !firstLoad ? appendStart(logWindow.lines, lines) : lines.length
    const appended = lines.length - tail
    const appendFrom =
      sameShard && !firstLoad && appended > 0 && appended <= MAX_ANIMATED_APPEND
        ? tail
        : lines.length
    setLogWindow({ shard, lines, appendFrom })
  }
  const animatedFrom = effects.motionEnabled ? logWindow.appendFrom : lines.length
  const keys = useMemo(() => lineKeys(lines), [lines])
  const virtual = useVirtualLogRows({ keys, lines, follow, scrollRef: bodyRef })

  return (
    <Card
      enterIndex={enterIndex}
      className={cn('flex h-full min-h-0 min-w-0 flex-col overflow-hidden', className)}
    >
      <ToastOnChange
        message={activeError ? describeError(activeError) : null}
        onceKey={`logs:${view}:${shard ?? 'none'}`}
      />
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <TerminalIcon size={15} className="text-faint" />
            日志
            {activeCluster ? (
              <span className="font-mono text-xs font-normal text-faint">{activeCluster}</span>
            ) : null}
          </span>
        }
        subtitle={
          activePath ? (
            <span className="font-mono text-xs">{activePath}</span>
          ) : view === 'raw' ? (
            '最近 200 行 · 2s 刷新'
          ) : undefined
        }
        aside={
          <div className="flex flex-wrap items-center justify-end gap-1.5">
            <SegmentedTabs
              ariaLabel="日志视图"
              items={[
                {
                  value: 'structured',
                  label: (
                    <span className="inline-flex items-center gap-1.5">
                      序列化日志
                      <span title="实验" aria-label="实验">
                        <Badge tone="warn">实验</Badge>
                      </span>
                    </span>
                  ),
                },
                { value: 'raw', label: '原生日志' },
              ]}
              value={view}
              onChange={(next) => setView(next as LogView)}
            />
            {tabItems.length > 0 ? (
              <SegmentedTabs
                ariaLabel="日志 shard"
                items={tabItems}
                value={shard ?? tabItems[0].value}
                onChange={setActiveShard}
              />
            ) : null}
            <label className="flex items-center gap-1.5 text-xs text-muted">
              <Toggle checked={follow} onChange={setFollow} label="自动跟随最新日志" />
              跟随
            </label>
            <IconButton
              label="刷新日志"
              onClick={() => void requestLogsRefresh()}
              disabled={logsRefreshing || shard === null}
            >
              {logsRefreshing ? <Spinner size={14} /> : <RefreshIcon size={14} />}
            </IconButton>
          </div>
        }
      />

      <div
        ref={bodyRef}
        className="scroll-slim min-h-0 flex-1 overflow-auto bg-transparent font-mono text-xs leading-[1.7]"
        aria-live="polite"
        aria-busy={logsRefreshing}
      >
        {logsRefreshing ? (
          <div
            key="logs-refresh-loading"
            data-logs-refresh-loading="1"
            className={cn(effects.motionEnabled && 'animate-fade-in')}
          >
            <SkeletonRows rows={8} animated={effects.motionEnabled} />
          </div>
        ) : loading && shards.length === 0 ? (
          <SkeletonRows rows={8} />
        ) : shards.length === 0 ? (
          <EmptyState
            icon={<TerminalIcon size={36} />}
            title={allShards.length === 0 ? '还没有可用的 shard' : '没有选中的 shard'}
            description={
              allShards.length === 0
                ? '先应用一个存档并启动实例；GET /api/console/shards 会给出可用的 console 通道与日志文件。'
                : '在启停控制台勾选至少一个 shard（master 必选）。'
            }
          />
        ) : view === 'structured' ? (
          structured.error ? (
            null
          ) : structured.isPending ? (
            <SkeletonRows rows={8} />
          ) : !structured.data ||
            !structured.data.stages.some(
              (stage) => stage.summary.lines > 0 || stage.steps.length > 0,
            ) ? (
            <div className="grid h-full place-items-center px-6 text-center">
              <div>
                <TerminalIcon size={30} className="mx-auto text-faint" />
                <p className="mt-2 text-sm text-muted">日志文件还没有内容</p>
                <p className="mt-1 text-xs text-faint">
                  {activeShard?.log_exists
                    ? '文件存在但为空；实例开始输出后会出现在这里。'
                    : '日志文件尚未生成。'}
                </p>
              </div>
            </div>
          ) : (
            <StructuredLogs stages={structured.data.stages} />
          )
        ) : logs.error ? (
          null
        ) : logs.isPending ? (
          <SkeletonRows rows={8} />
        ) : lines.length === 0 ? (
          <div className="grid h-full place-items-center px-6 text-center">
            <div>
              <TerminalIcon size={30} className="mx-auto text-faint" />
              <p className="mt-2 text-sm text-muted">日志文件还没有内容</p>
              <p className="mt-1 text-xs text-faint">
                {activeShard?.log_exists ? '文件存在但为空；实例开始输出后会出现在这里。' : '日志文件尚未生成。'}
              </p>
            </div>
          </div>
        ) : (
          <div
            ref={virtual.contentRef}
            className="relative py-1"
            style={{
              height: virtual.totalHeight + 8,
              width: virtual.contentWidth > 0 ? virtual.contentWidth : undefined,
              minWidth: '100%',
            }}
          >
            {Array.from({ length: Math.max(0, virtual.end - virtual.start) }, (_, offset) => {
              const index = virtual.start + offset
              return (
                <div
                  key={keys[index]}
                  data-log-key={keys[index]}
                  style={{ position: 'absolute', left: 0, right: 0, top: virtual.offsets[index] + 4 }}
                >
                  <LogRow
                    index={index}
                    line={lines[index]}
                    animate={index >= animatedFrom}
                  />
                </div>
              )
            })}
          </div>
        )}
      </div>

      <CommandBar key={`${shard ?? 'none'}:${shards.map((item) => item.name).join(',')}`} shard={shard} shards={shards} />
    </Card>
  )
}

const LogRow = memo(function LogRow({
  index,
  line,
  animate,
}: {
  index: number
  line: string
  animate: boolean
}) {
  const parsed = formatLogLine(line)
  return (
    <div
      className={cn(
        'flex items-start gap-2 px-2.5 py-0.5 hover:bg-hover/25',
        animate && 'log-line-enter',
      )}
    >
      <span className="w-9 shrink-0 text-right text-faint select-none">{index + 1}</span>
      {parsed.parsed ? <FormattedLine parsed={parsed} /> : (
        <span className="min-w-0 flex-1 whitespace-pre-wrap break-words text-muted">{parsed.raw}</span>
      )}
    </div>
  )
})

function FormattedLine({ parsed }: { parsed: ParsedLogLine }) {
  return (
    <>
      <span className="w-[132px] shrink-0 truncate text-faint" title={parsed.timestamp ?? undefined}>
        {parsed.timestamp ?? '—'}
      </span>
      <span
        className={cn(
          'mt-px inline-flex h-[17px] w-[48px] shrink-0 items-center justify-center rounded border text-[10px] leading-none',
          LEVEL_TONE[parsed.level ?? ''] ?? 'border-line bg-transparent text-faint',
        )}
      >
        {parsed.level ?? 'LOG'}
      </span>
      <span className="w-[120px] shrink-0 truncate text-faint" title={parsed.source ?? undefined}>
        {parsed.source ?? ''}
      </span>
      <span className="min-w-0 flex-1 whitespace-pre-wrap break-words text-ink">{parsed.message}</span>
    </>
  )
}
