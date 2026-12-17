import { useState } from 'react'
import { useLogRangeQuery } from '../../app/queries'
import { describeError } from '../../lib/api/client'
import type {
  StructuredLogError,
  StructuredLogStage,
  StructuredLogStatus,
  StructuredLogStep,
} from '../../lib/api/types'
import { cn } from '../../lib/format'
import {
  AlertIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  XIcon,
} from '../../components/icons'
import { Badge, StatusDot, type Tone } from '../../components/ui/Badge'
import { Button } from '../../components/ui/Button'
import { Spinner } from '../../components/ui/Spinner'

const CHILD_PAGE = 100
const RAW_RANGE_LIMIT = 500

const STATUS_TONE: Record<StructuredLogStatus, Tone> = {
  pending: 'neutral',
  running: 'info',
  ok: 'success',
  warn: 'warn',
  error: 'danger',
  skipped: 'neutral',
  disabled: 'warn',
  stopped: 'neutral',
}

const STATUS_LABEL: Record<StructuredLogStatus, string> = {
  pending: '等待',
  running: '运行中',
  ok: '完成',
  warn: '警告',
  error: '失败',
  skipped: '跳过',
  disabled: '已禁用',
  stopped: '已停止',
}

const STATUS_TEXT: Record<StructuredLogStatus, string> = {
  pending: 'text-muted',
  running: 'text-info-text',
  ok: 'text-success-text',
  warn: 'text-warn-text',
  error: 'text-danger-text',
  skipped: 'text-faint',
  disabled: 'text-warn-text',
  stopped: 'text-muted',
}

function StatusIcon({ status }: { status: StructuredLogStatus }) {
  if (status === 'running') return <Spinner size={12} className="text-info-text" />
  if (status === 'ok') return <CheckIcon size={12} className="shrink-0 text-success-text" />
  if (status === 'error') return <XIcon size={12} className="shrink-0 text-danger-text" />
  if (status === 'warn' || status === 'disabled') {
    return <AlertIcon size={12} className="shrink-0 text-warn-text" />
  }
  return <StatusDot tone={STATUS_TONE[status]} className="mx-[2.5px]" />
}

function lineRange(range: [number, number]): string | null {
  if (range[0] <= 0) return null
  return range[0] === range[1] ? `L${range[0]}` : `L${range[0]}–L${range[1]}`
}

export function StructuredLogs({
  stages,
  shard,
}: {
  stages: StructuredLogStage[]
  shard: string | null
}) {
  return (
    <div className="py-1">
      {stages.map((stage) => (
        <StageSection key={stage.id} stage={stage} shard={shard} />
      ))}
    </div>
  )
}

function StageSection({ stage, shard }: { stage: StructuredLogStage; shard: string | null }) {
  const range = lineRange(stage.line_range)
  return (
    <section data-log-stage={stage.id} className="border-b border-line/60 last:border-b-0">
      <div className="flex items-center gap-2 bg-hover/15 px-2.5 py-1.5">
        <StatusIcon status={stage.status} />
        <span className="shrink-0 text-xs font-semibold text-ink">{stage.title}</span>
        <Badge tone={STATUS_TONE[stage.status]}>{STATUS_LABEL[stage.status]}</Badge>
        <span className="min-w-0 flex-1 truncate text-[11px] text-faint">{stage.id}</span>
        {range ? <span className="shrink-0 text-[11px] text-faint">{range}</span> : null}
      </div>
      {stage.steps.length > 0 ? (
        <div className="py-0.5">
          {stage.steps.map((step, index) => (
            <StepRow
              key={step.id}
              step={step}
              shard={shard}
              path={`${index + 1}`}
              depth={0}
            />
          ))}
        </div>
      ) : null}
    </section>
  )
}

function StepRow({
  step,
  shard,
  path,
  depth,
}: {
  step: StructuredLogStep
  shard: string | null
  path: string
  depth: number
}) {
  const [open, setOpen] = useState(false)
  const [childLimit, setChildLimit] = useState(CHILD_PAGE)
  const [showRaw, setShowRaw] = useState(false)
  const hasChildren = step.children.length > 0
  const hasErrors = step.errors.length > 0
  const expandable = hasChildren || hasErrors
  const range = lineRange(step.line_range)
  const indent = depth * 16

  return (
    <div data-log-step={step.id} className="px-1.5">
      <button
        type="button"
        className="flex w-full items-start gap-1.5 rounded px-1 py-0.5 text-left hover:bg-hover/25"
        style={{ paddingLeft: indent + 4 }}
        onClick={() => {
          if (expandable) setOpen((value) => !value)
        }}
        aria-expanded={expandable ? open : undefined}
      >
        <span className="mt-0.5 flex w-3.5 shrink-0 justify-center text-faint">
          {hasChildren ? (
            open ? (
              <ChevronDownIcon size={12} />
            ) : (
              <ChevronRightIcon size={12} />
            )
          ) : null}
        </span>
        <span className="mt-0.5 flex shrink-0 items-center">
          <StatusIcon status={step.status} />
        </span>
        <span className="shrink-0 text-faint">step {path}:</span>
        <span className="min-w-0 flex-1 truncate text-ink" title={step.title}>
          {step.title}
        </span>
        <span className={cn('shrink-0 text-[11px]', STATUS_TEXT[step.status])}>
          {STATUS_LABEL[step.status]}
        </span>
        {range ? <span className="shrink-0 text-[11px] text-faint">{range}</span> : null}
      </button>

      {hasErrors ? (
        <div className="space-y-0.5 pb-0.5" style={{ paddingLeft: indent + 24 }}>
          {step.errors.map((error, index) => (
            <ErrorSummary
              key={`${error.message}:${index}`}
              error={error}
              shard={shard}
              open={open}
            />
          ))}
        </div>
      ) : null}

      {open ? (
        <div className="space-y-0.5 pb-1" style={{ paddingLeft: indent + 24 }}>
          {hasChildren ? (
            <div>
              {step.children.slice(0, childLimit).map((child, index) => (
                <StepRow
                  key={child.id}
                  step={child}
                  shard={shard}
                  path={`${path}.${index + 1}`}
                  depth={depth + 1}
                />
              ))}
              {step.children.length > childLimit ? (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => setChildLimit((value) => value + CHILD_PAGE)}
                >
                  显示更多
                </Button>
              ) : null}
            </div>
          ) : null}
          {step.line_range[0] > 0 ? (
            <div>
              <Button size="sm" variant="ghost" onClick={() => setShowRaw((value) => !value)}>
                原始日志
              </Button>
              {showRaw ? (
                <RawLogRange
                  shard={shard}
                  start={step.line_range[0]}
                  end={step.line_range[1]}
                />
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}

function ErrorSummary({
  error,
  shard,
  open,
}: {
  error: StructuredLogError
  shard: string | null
  open: boolean
}) {
  const [showRaw, setShowRaw] = useState(false)
  const timeText =
    error.first_ts || error.last_ts
      ? `${error.first_ts ?? '—'}${
          error.last_ts && error.last_ts !== error.first_ts ? ` → ${error.last_ts}` : ''
        }`
      : null
  const range = lineRange([error.first_line, error.last_line])

  return (
    <div
      data-log-error={error.message}
      className="rounded border border-danger/25 bg-danger/5 px-1.5 py-0.5 font-mono text-[11px]"
    >
      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <span className="shrink-0 font-semibold text-danger-text">×{error.count}</span>
        <span className={cn('min-w-0 flex-1 break-words text-ink', !open && 'truncate')}>
          {error.message}
        </span>
        {timeText ? <span className="shrink-0 text-faint">{timeText}</span> : null}
      </div>
      {open ? (
        <div className="mt-1 space-y-1">
          {error.sample_lines.length > 0 ? (
            <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words text-faint">
              {error.sample_lines.join('\n')}
            </pre>
          ) : null}
          <div className="flex flex-wrap items-center gap-2 text-faint">
            {range ? <span>{range}</span> : null}
            {error.first_line > 0 ? (
              <Button size="sm" variant="ghost" onClick={() => setShowRaw((value) => !value)}>
                原始日志
              </Button>
            ) : null}
          </div>
          {showRaw ? (
            <RawLogRange shard={shard} start={error.first_line} end={error.last_line} />
          ) : null}
        </div>
      ) : null}
    </div>
  )
}

function RawLogRange({ shard, start, end }: { shard: string | null; start: number; end: number }) {
  const from = Math.max(1, start)
  const count = Math.min(RAW_RANGE_LIMIT, Math.max(1, end - from + 1))
  const query = useLogRangeQuery(shard, from, count)

  if (query.isPending) {
    return (
      <div className="flex items-center gap-1.5 py-1 text-faint">
        <Spinner size={12} />
      </div>
    )
  }
  if (query.error) {
    return <div className="py-1 text-danger-text">{describeError(query.error)}</div>
  }
  const lines = query.data?.lines ?? []
  if (lines.length === 0) return null
  return (
    <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words text-faint">
      {lines.map((line, index) => `${from + index}: ${line}`).join('\n')}
    </pre>
  )
}
