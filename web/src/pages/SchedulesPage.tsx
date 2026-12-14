import { useMemo, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useActiveSaveQuery, useSavesQuery } from '../app/queries'
import { useEffects } from '../app/effects'
import {
  ClockIcon,
  EditIcon,
  PlayIcon,
  PlusIcon,
  RefreshIcon,
  TrashIcon,
} from '../components/icons'
import { Badge, type Tone } from '../components/ui/Badge'
import { Button, IconButton } from '../components/ui/Button'
import { Card, CardHeader } from '../components/ui/Card'
import { Dialog } from '../components/ui/Dialog'
import { Field, Select, Textarea, TextInput, Toggle } from '../components/ui/Field'
import { PageHeader } from '../components/ui/PageHeader'
import { EmptyState, ErrorState, SkeletonRows } from '../components/ui/State'
import { Spinner } from '../components/ui/Spinner'
import { ToastOnChange } from '../components/ui/ToastOnChange'
import { toast } from '../components/ui/toast'
import { ApiError, describeError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import type { Schedule, ScheduleStatus, ScheduleWriteBody } from '../lib/api/types'
import { describeCron } from '../lib/cron'
import { cn, formatRelativeFuture, formatUnixTime } from '../lib/format'
import { useDebouncedValue } from '../lib/useDebouncedValue'
import { useMediaQuery } from '../lib/useMediaQuery'

const STATUS_TONE: Record<ScheduleStatus, Tone> = {
  ok: 'success',
  skipped: 'warn',
  error: 'danger',
}

export function SchedulesPage() {
  const queryClient = useQueryClient()
  const effects = useEffects()
  const desktop = useMediaQuery('(min-width: 901px)')
  const active = useActiveSaveQuery()
  const saves = useSavesQuery()
  const [autoRefresh, setAutoRefresh] = useState(true)
  const [editing, setEditing] = useState<{ mode: 'create' | 'edit'; schedule?: Schedule } | null>(null)
  const [deleting, setDeleting] = useState<Schedule | null>(null)
  const schedulesRefreshRef = useRef(false)
  const [schedulesRefreshing, setSchedulesRefreshing] = useState(false)

  const schedules = useQuery({
    queryKey: ['schedules'],
    queryFn: ({ signal }) => api.schedules(signal),
    refetchInterval: autoRefresh ? 5000 : false,
  })
  const items = schedules.data?.schedules ?? []
  async function requestSchedulesRefresh() {
    if (schedulesRefreshRef.current) return
    schedulesRefreshRef.current = true
    setSchedulesRefreshing(true)
    try {
      await schedules.refetch()
    } catch {
      // 查询错误由 ToastOnChange 呈现。
    } finally {
      schedulesRefreshRef.current = false
      setSchedulesRefreshing(false)
    }
  }
  const activeEntry = saves.data?.find((save) => save.cluster === active.data) ?? null
  const targetOptions = useMemo(() => {
    const names = ['master']
    for (const shard of activeEntry?.shards ?? []) {
      if (!shard.is_master && !names.includes(shard.name)) names.push(shard.name)
    }
    const editingTarget = editing?.schedule?.target.shard
    if (editingTarget && !names.includes(editingTarget)) names.push(editingTarget)
    return names
  }, [activeEntry, editing])

  const toggle = useMutation({
    mutationFn: (input: { schedule: Schedule; enabled: boolean }) =>
      api.updateSchedule(input.schedule.id, { enabled: input.enabled }),
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: ['schedules'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })

  const run = useMutation({
    mutationFn: (schedule: Schedule) => api.runSchedule(schedule.id),
    onSuccess: async (result, schedule) => {
      if (result.status === 'ok') {
        toast.success(`${schedule.name}：已送进控制台（不代表脚本执行成功）`)
      } else if (result.status === 'skipped') {
        toast.warn(`${schedule.name}：skipped · ${result.error ?? '控制台通道未就绪'}`)
      } else {
        toast.error(`${schedule.name}：error · ${result.error ?? '未知错误'}`)
      }
      await queryClient.invalidateQueries({ queryKey: ['schedules'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })

  const remove = useMutation({
    mutationFn: (schedule: Schedule) => api.deleteSchedule(schedule.id),
    onSuccess: async (_result, schedule) => {
      toast.success(`已删除 ${schedule.name}`)
      setDeleting(null)
      await queryClient.invalidateQueries({ queryKey: ['schedules'] })
    },
    onError: (error) => toast.error(describeError(error)),
  })

  return (
    <div className="flex h-full min-h-0 flex-col">
      <PageHeader
        eyebrow="Schedules"
        title="定时任务"
        description="到点通过控制台把 Lua 送进指定 shard；cron 按服务器本地时区。"
        actions={
          <>
            <Button
              size="sm"
              variant="primary"
              icon={<PlusIcon size={13} />}
              onClick={() => setEditing({ mode: 'create' })}
            >
              新建
            </Button>
            <IconButton
              label="刷新定时任务"
              onClick={() => void requestSchedulesRefresh()}
              disabled={schedulesRefreshing}
            >
              {schedulesRefreshing ? <Spinner size={14} /> : <RefreshIcon size={14} />}
            </IconButton>
            <label className="flex items-center gap-1.5 text-xs text-muted">
              <Toggle checked={autoRefresh} onChange={setAutoRefresh} label="5 秒自动刷新" />
              自动刷新
            </label>
          </>
        }
      />

      <div className="scroll-slim min-h-0 flex-1 overflow-y-auto p-4">
        <div className="mx-auto flex max-w-[1500px] flex-col gap-3">
          <Card padded radius={8} className="!rounded-lg !px-3.5 !py-2.5 text-sm text-muted">
            <span className="font-medium text-ink">「ok」只代表脚本已送进控制台（FIFO），不代表脚本执行成功。</span>{' '}
            真正的执行结果要看日志/角色面板；skipped 表示服务没起或目标 shard 没跑。
          </Card>

          <ToastOnChange
            message={schedules.error ? describeError(schedules.error) : null}
            onceKey="schedules"
          />

          <Card enterIndex={0} className="overflow-hidden">
            <CardHeader
              title={
                <span className="inline-flex items-center gap-2">
                  <ClockIcon size={15} className="text-faint" />
                  定时任务
                </span>
              }
              subtitle="名称 / cron / 下次执行 / 目标 shard / 上次结果 / 启停"
              aside={<Badge tone="neutral">{items.length} 条</Badge>}
            />
            <div aria-live="polite" aria-busy={schedulesRefreshing}>
            {schedulesRefreshing ? (
              <div
                key="schedules-refresh-loading"
                data-schedules-refresh-loading="1"
                className={cn('py-1', effects.motionEnabled && 'animate-fade-in')}
              >
                <SkeletonRows rows={5} animated={effects.motionEnabled} />
              </div>
            ) : schedules.isPending ? (
              <SkeletonRows rows={5} />
            ) : schedules.error && !schedules.data ? (
              <ErrorState
                message={describeError(schedules.error)}
                onRetry={() => void schedules.refetch()}
              />
            ) : items.length === 0 ? (
              <EmptyState
                icon={<ClockIcon size={40} />}
                title="还没有定时任务"
                description="到点通过控制台把 Lua 送进指定 shard。"
                action={
                  <Button variant="primary" size="sm" icon={<PlusIcon size={13} />} onClick={() => setEditing({ mode: 'create' })}>
                    新建
                  </Button>
                }
              />
            ) : desktop ? (
              <div className="scroll-slim overflow-x-auto">
                <table className="w-full min-w-[1080px] text-sm">
                  <thead className="text-xs tracking-wide text-faint">
                    <tr className="border-b border-line">
                      <th className="px-3 py-2 text-left font-medium">名称</th>
                      <th className="px-3 py-2 text-left font-medium">cron</th>
                      <th className="px-3 py-2 text-left font-medium">下次执行</th>
                      <th className="px-3 py-2 text-left font-medium">目标 shard</th>
                      <th className="px-3 py-2 text-left font-medium">上次结果</th>
                      <th className="px-3 py-2 text-left font-medium">启停</th>
                      <th className="px-3 py-2 text-right font-medium">操作</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-line">
                    {items.map((schedule) => (
                      <tr key={schedule.id} className="hover:bg-hover/20">
                        <td className="max-w-[220px] px-3 py-2">
                          <p className="truncate font-medium text-ink" title={schedule.name}>
                            {schedule.name}
                          </p>
                          <p className="text-xs text-faint">游戏定时 · Lua</p>
                        </td>
                        <td className="px-3 py-2">
                          <CronCell cron={schedule.cron} />
                        </td>
                        <td className="px-3 py-2">
                          <NextRunCell schedule={schedule} />
                        </td>
                        <td className="px-3 py-2">
                          <code className="rounded border border-line px-1.5 py-0.5 font-mono text-xs text-muted">
                            {schedule.target.shard}
                          </code>
                        </td>
                        <td className="px-3 py-2">
                          <LastRunCell schedule={schedule} />
                        </td>
                        <td className="px-3 py-2">
                          <Toggle
                            checked={schedule.enabled}
                            onChange={(enabled) => toggle.mutate({ schedule, enabled })}
                            disabled={toggle.isPending && toggle.variables?.schedule.id === schedule.id}
                            label={`启停 ${schedule.name}`}
                          />
                        </td>
                        <td className="px-3 py-2 text-right">
                          <div className="flex items-center justify-end gap-1.5">
                            <Button size="sm" variant="secondary" icon={<EditIcon size={12} />} onClick={() => setEditing({ mode: 'edit', schedule })}>
                              编辑
                            </Button>
                            <Button
                              size="sm"
                              variant="secondary"
                              icon={<PlayIcon size={12} />}
                              loading={run.isPending && run.variables?.id === schedule.id}
                              onClick={() => run.mutate(schedule)}
                            >
                              立即执行
                            </Button>
                            <Button size="sm" variant="danger" icon={<TrashIcon size={12} />} onClick={() => setDeleting(schedule)}>
                              删除
                            </Button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="divide-y divide-line">
                {items.map((schedule) => (
                  <div key={schedule.id} className="flex flex-col gap-2 px-3 py-3">
                    <div className="flex items-start gap-2">
                      <div className="min-w-0 flex-1">
                        <p className="truncate font-medium text-ink">{schedule.name}</p>
                        <p className="text-xs text-faint">游戏定时 · Lua</p>
                      </div>
                      <Toggle
                        checked={schedule.enabled}
                        onChange={(enabled) => toggle.mutate({ schedule, enabled })}
                        disabled={toggle.isPending && toggle.variables?.schedule.id === schedule.id}
                        label={`启停 ${schedule.name}`}
                      />
                    </div>
                    <div className="grid gap-2 sm:grid-cols-2">
                      <CronCell cron={schedule.cron} />
                      <NextRunCell schedule={schedule} />
                      <div>
                        <p className="text-xs text-faint">目标 shard</p>
                        <code className="font-mono text-sm text-ink">{schedule.target.shard}</code>
                      </div>
                      <LastRunCell schedule={schedule} />
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      <Button size="sm" variant="secondary" icon={<EditIcon size={12} />} onClick={() => setEditing({ mode: 'edit', schedule })}>
                        编辑
                      </Button>
                      <Button
                        size="sm"
                        variant="secondary"
                        icon={<PlayIcon size={12} />}
                        loading={run.isPending && run.variables?.id === schedule.id}
                        onClick={() => run.mutate(schedule)}
                      >
                        立即执行
                      </Button>
                      <Button size="sm" variant="danger" icon={<TrashIcon size={12} />} onClick={() => setDeleting(schedule)}>
                        删除
                      </Button>
                    </div>
                  </div>
                ))}
              </div>
            )}
            </div>
          </Card>
        </div>
      </div>

      {editing ? (
        <ScheduleDialog
          key={editing.mode === 'edit' ? editing.schedule?.id : 'create'}
          mode={editing.mode}
          schedule={editing.schedule}
          targetOptions={targetOptions}
          onClose={() => setEditing(null)}
          onSaved={async () => {
            setEditing(null)
            await queryClient.invalidateQueries({ queryKey: ['schedules'] })
          }}
        />
      ) : null}

      <Dialog
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        title={`删除定时任务 ${deleting?.name ?? ''}`}
        description="删除后不会再触发；历史 last_run 一并移除。"
        footer={
          <>
            <Button variant="ghost" onClick={() => setDeleting(null)} disabled={remove.isPending}>
              取消
            </Button>
            <Button
              variant="danger"
              loading={remove.isPending}
              onClick={() => deleting && remove.mutate(deleting)}
            >
              确认删除
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          {deleting ? `${deleting.name} · ${deleting.cron} → ${deleting.target.shard}` : ''}
        </p>
      </Dialog>
    </div>
  )
}

function CronCell({ cron }: { cron: string }) {
  return (
    <div>
      <code className="font-mono text-xs text-ink">{cron}</code>
      <p className="text-xs text-faint">{describeCron(cron)}</p>
    </div>
  )
}

function NextRunCell({ schedule }: { schedule: Schedule }) {
  if (!schedule.enabled || schedule.next_run === null) {
    return <span className="text-sm text-faint">已禁用</span>
  }
  return (
    <div>
      <p className="text-sm text-ink">{formatRelativeFuture(schedule.next_run)}</p>
      <p className="text-xs text-faint">{formatUnixTime(schedule.next_run)}</p>
    </div>
  )
}

function LastRunCell({ schedule }: { schedule: Schedule }) {
  const last = schedule.last_run
  if (!last) return <span className="text-sm text-faint">尚无</span>
  const skippedNote =
    last.status === 'skipped'
      ? last.error?.includes('no running')
        ? '服务未运行'
        : '控制台通道未就绪（服务没起或该 shard 没跑）'
      : null
  return (
    <div className="min-w-0">
      <div className="flex flex-wrap items-center gap-1.5">
        <Badge tone={STATUS_TONE[last.status]}>{last.status}</Badge>
        <span className="text-xs text-faint">{formatUnixTime(last.at)}</span>
      </div>
      {last.error ? (
        <p className="max-w-[220px] truncate text-xs text-faint" title={last.error}>
          {last.error}
        </p>
      ) : null}
      {skippedNote ? <p className="mt-0.5 text-xs text-warn-text">{skippedNote}</p> : null}
    </div>
  )
}

function ScheduleDialog({
  mode,
  schedule,
  targetOptions,
  onClose,
  onSaved,
}: {
  mode: 'create' | 'edit'
  schedule?: Schedule
  targetOptions: string[]
  onClose: () => void
  onSaved: () => Promise<void>
}) {
  const [name, setName] = useState(schedule?.name ?? '')
  const [cron, setCron] = useState(schedule?.cron ?? '0 4 * * *')
  const [script, setScript] = useState(schedule?.script ?? '')
  const [target, setTarget] = useState(schedule?.target.shard ?? 'master')
  const [enabled, setEnabled] = useState(schedule?.enabled ?? true)
  const [dialogError, setDialogError] = useState<string | null>(null)
  const debouncedCron = useDebouncedValue(cron, 300)
  const preview = useQuery({
    queryKey: ['schedule-preview', debouncedCron],
    queryFn: ({ signal }) => api.schedulePreview(debouncedCron, 3, signal),
    enabled: debouncedCron.trim() !== '',
    retry: false,
  })
  const previewError =
    preview.error instanceof ApiError
      ? (preview.error.detail ?? preview.error.message)
      : preview.error
        ? describeError(preview.error)
        : null
  const scriptBytes = new TextEncoder().encode(script).length
  const valid =
    name.trim() !== '' &&
    name.length <= 100 &&
    script.trim() !== '' &&
    scriptBytes <= 8192 &&
    target !== '' &&
    cron.trim() !== '' &&
    !preview.isPending &&
    !preview.error &&
    (preview.data?.next.length ?? 0) > 0

  const save = useMutation({
    mutationFn: () => {
      const body: ScheduleWriteBody = {
        name: name.trim(),
        cron: cron.trim(),
        script,
        target: { shard: target },
        enabled,
        type: 'lua',
      }
      return mode === 'edit' && schedule
        ? api.updateSchedule(schedule.id, body)
        : api.createSchedule(body)
    },
    onSuccess: async () => {
      toast.success(mode === 'edit' ? '定时任务已更新' : '定时任务已创建')
      await onSaved()
    },
    onError: (error) => setDialogError(describeError(error)),
  })

  return (
    <Dialog
      open
      onClose={onClose}
      title={mode === 'edit' ? '编辑定时任务' : '新建定时任务'}
      description="cron 使用服务器本地时区；ok 仅表示已写入控制台 FIFO。"
      footer={
        <>
          <Button variant="ghost" onClick={onClose} disabled={save.isPending}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={save.isPending}
            disabled={!valid}
            onClick={() => {
              setDialogError(null)
              save.mutate()
            }}
          >
            {mode === 'edit' ? '保存修改' : '创建'}
          </Button>
        </>
      }
    >
      <div className="grid gap-3">
        <ToastOnChange message={dialogError} />
        <Field label="名称" hint={`${name.length} / 100`} htmlFor="schedule-name">
          <TextInput id="schedule-name" value={name} maxLength={100} onChange={(event) => setName(event.target.value)} placeholder="每天凌晨存档" />
        </Field>
        <Field label="类型" hint="当前仅支持游戏定时" htmlFor="schedule-type">
          <Select id="schedule-type" value="lua" disabled onChange={() => undefined}>
            <option value="lua">游戏定时 · 执行 Lua</option>
          </Select>
        </Field>
        <Field
          label="cron 表达式"
          hint="5 段（分 时 日 月 周）或 6 段（秒 分 时 日 月 周）；服务器本地时区"
          error={previewError ?? undefined}
          htmlFor="schedule-cron"
        >
          <TextInput
            id="schedule-cron"
            value={cron}
            onChange={(event) => setCron(event.target.value)}
            className="font-mono"
            placeholder="0 4 * * *"
          />
        </Field>
        <Card padded radius={8} className="!rounded-lg !px-3 !py-2 text-sm">
          {cron.trim() === '' ? (
            <span className="text-faint">输入 cron 后显示接下来三次执行时间。</span>
          ) : preview.isPending ? (
            <span className="text-faint">计算中…</span>
          ) : previewError ? (
            <span className="text-danger-text">{previewError}</span>
          ) : (
            <span className="text-muted">
              接下来三次：
              <span className="ml-1 font-mono text-ink">
                {(preview.data?.next ?? []).map((value) => formatUnixTime(value)).join(' · ')}
              </span>
            </span>
          )}
        </Card>
        <Field label="目标 shard" hint="master 由后端按 is_master 选择；其他为存档具名 shard" htmlFor="schedule-target">
          <Select id="schedule-target" value={target} onChange={(event) => setTarget(event.target.value)}>
            {targetOptions.map((shard) => (
              <option key={shard} value={shard}>
                {shard}
              </option>
            ))}
          </Select>
        </Field>
        <Field label="Lua 脚本" hint={`${script.split('\n').length} 行 · ${scriptBytes} / 8192 字节`} htmlFor="schedule-script">
          <Textarea
            id="schedule-script"
            value={script}
            maxLength={8192}
            rows={10}
            spellCheck={false}
            onChange={(event) => setScript(event.target.value)}
            className="font-mono text-sm"
            placeholder="c_save()"
          />
        </Field>
        <label className="flex items-center gap-2 text-sm text-muted">
          <Toggle checked={enabled} onChange={setEnabled} label="启用定时任务" />
          启用
        </label>
      </div>
    </Dialog>
  )
}
