import { useEffect, useRef, useState } from 'react'
import { useLogsQuery, useStateQuery } from '../../app/queries'
import { RefreshIcon, TerminalIcon } from '../../components/icons'
import { IconButton } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { Toggle } from '../../components/ui/Field'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { EmptyState, SkeletonRows } from '../../components/ui/State'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { describeError } from '../../lib/api/client'
import { cn } from '../../lib/format'
import { CommandBar } from './CommandBar'
import { formatLogLine, type ParsedLogLine } from './logFormat'
import { useShardSelection } from '../control/shard-selection-context'

const LEVEL_TONE: Record<string, string> = {
  ERROR: 'border-danger/30 bg-danger/10 text-danger-text',
  FATAL: 'border-danger/30 bg-danger/10 text-danger-text',
  CRITICAL: 'border-danger/30 bg-danger/10 text-danger-text',
  WARN: 'border-warn/30 bg-warn/10 text-warn-text',
  INFO: 'border-line bg-transparent text-muted',
  DEBUG: 'border-line bg-transparent text-faint',
  TRACE: 'border-line bg-transparent text-faint',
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
  const logs = useLogsQuery(shard, 200)
  const [follow, setFollow] = useState(true)
  const bodyRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!follow) return
    const element = bodyRef.current
    if (element) element.scrollTop = element.scrollHeight
  }, [logs.data?.lines, follow, shard])

  const activeShard = shards.find((item) => item.name === shard) ?? null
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
  const lines = logs.data?.lines ?? []

  return (
    <Card
      enterIndex={enterIndex}
      className={cn('flex h-full min-h-0 min-w-0 flex-col overflow-hidden', className)}
    >
      <ToastOnChange
        message={logs.error ? describeError(logs.error) : null}
        onceKey={`logs:${shard ?? 'none'}`}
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
          logs.data?.path ? (
            <span className="font-mono text-xs">{logs.data.path}</span>
          ) : (
            '最近 200 行 · 2s 刷新'
          )
        }
        aside={
          <div className="flex flex-wrap items-center justify-end gap-1.5">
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
            <IconButton label="刷新日志" onClick={() => void logs.refetch()}>
              <RefreshIcon size={14} />
            </IconButton>
          </div>
        }
      />

      <div
        ref={bodyRef}
        className="scroll-slim min-h-0 flex-1 overflow-auto bg-transparent font-mono text-xs leading-[1.7]"
      >
        {loading && shards.length === 0 ? (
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
          <div className="min-w-max py-1">
            {lines.map((line, index) => (
              <LogRow key={`${index}-${line.slice(0, 24)}`} index={index} line={line} />
            ))}
          </div>
        )}
      </div>

      <CommandBar key={`${shard ?? 'none'}:${shards.map((item) => item.name).join(',')}`} shard={shard} shards={shards} />
    </Card>
  )
}

function LogRow({ index, line }: { index: number; line: string }) {
  const parsed = formatLogLine(line)
  return (
    <div className="flex items-start gap-2 px-2.5 py-0.5 hover:bg-hover/25">
      <span className="w-9 shrink-0 text-right text-faint select-none">{index + 1}</span>
      {parsed.parsed ? <FormattedLine parsed={parsed} /> : (
        <span className="min-w-0 flex-1 whitespace-pre-wrap break-words text-muted">{parsed.raw}</span>
      )}
    </div>
  )
}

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
