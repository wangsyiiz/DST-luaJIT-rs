import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  useConfigQuery,
  useInstallQuery,
  useMetricsQuery,
  useSavesQuery,
  useStateQuery,
} from '../../app/queries'
import {
  ArchiveIcon,
  CheckIcon,
  CopyIcon,
  PlayIcon,
  PowerIcon,
  StopIcon,
} from '../../components/icons'
import { Badge } from '../../components/ui/Badge'
import { Button, IconButton } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { Dialog } from '../../components/ui/Dialog'
import { TextInput } from '../../components/ui/Field'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { EmptyState, LoadingBlock, SkeletonRows } from '../../components/ui/State'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { toast } from '../../components/ui/toast'
import { ApiError, describeError } from '../../lib/api/client'
import { api } from '../../lib/api/endpoints'
import type { ConfigValuesResponse } from '../../lib/api/types'
import { resolveCssColor } from '../../lib/cssColor'
import { writeClipboard } from '../../lib/clipboard'
import { cn, formatMB, formatUnixTime, formatUptime } from '../../lib/format'
import { useEffects } from '../../app/effects'
import { useIsDark } from '../../app/useIsDark'
import StarBorder from '../../components/rb/StarBorder/StarBorder'
import { useShardSelection } from './shard-selection-context'

type Vm = 'jit' | 'puc'

/** 历史配置 `game` 与 `puc` 等价。 */
function vmFromConfig(value: unknown): Vm {
  return value === 'puc' || value === 'game' ? 'puc' : 'jit'
}

/**
 * 运行中才出现的 StarBorder 外圈：只做装饰，尺寸/内边距不参与布局
 * （padding 归零、厚度 1px，外层盒子和按钮本身一致）。
 */
function StartGlow({ active, children }: { active: boolean; children: ReactNode }) {
  const dark = useIsDark()
  const tint = useMemo(
    () => ({
      light: resolveCssColor('var(--success)', dark ? '#56d364' : '#166b2f'),
      trail: resolveCssColor('var(--accent)', dark ? '#dedede' : '#171717'),
    }),
    [dark],
  )

  if (!active) return children

  return (
    <StarBorder
      as="div"
      radius={8}
      thickness={1}
      duration={4}
      trailLength={0.35}
      stars={1}
      glow={0.25}
      sparkle={false}
      hover="none"
      color={tint.light}
      trailColor={tint.trail}
      theme={dark ? 'dark' : 'light'}
      backgroundColor="transparent"
      borderColor="transparent"
      className="[&>canvas]:pointer-events-none [&>canvas]:z-[1]"
      style={{ padding: 0, margin: 0, background: 'transparent' }}
    >
      {children}
    </StarBorder>
  )
}

export function ControlConsole({
  enterIndex = 0,
  saveCardClassName,
  panelCardClassName,
}: {
  enterIndex?: number
  saveCardClassName?: string
  panelCardClassName?: string
}) {
  const queryClient = useQueryClient()
  const effects = useEffects()
  const state = useStateQuery()
  const config = useConfigQuery()
  const install = useInstallQuery()
  const savesQuery = useSavesQuery()
  const { activeCluster, shards, loading } = useShardSelection()
  const connect = useQuery({
    queryKey: ['connect', activeCluster],
    queryFn: ({ signal }) => api.connect(signal),
    enabled: activeCluster !== null,
    retry: false,
  })
  const connectInfo = connect.isSuccess ? (connect.data ?? null) : null
  const [vmSelection, setVmSelection] = useState<Vm | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [confirmStop, setConfirmStop] = useState(false)
  const [saveDialogOpen, setSaveDialogOpen] = useState(false)
  const [saveSearch, setSaveSearch] = useState('')
  const [applyError, setApplyError] = useState<string | null>(null)
  const [applyNotice, setApplyNotice] = useState<{ tone: 'success' | 'warn'; text: string } | null>(
    null,
  )
  const [copied, setCopied] = useState(false)
  const copyTimer = useRef<number | undefined>(undefined)
  const vmSaving = useRef(false)
  const jitMissingNotified = useRef(false)

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  async function copyConnectCommand() {
    if (!connectInfo) return
    try {
      await writeClipboard(connectInfo.command)
      setCopied(true)
      window.clearTimeout(copyTimer.current)
      copyTimer.current = window.setTimeout(() => setCopied(false), 2000)
    } catch {
      toast.error('复制失败')
    }
  }

  const running = state.data?.running ?? false
  const restartPending = running && activeCluster !== null && state.data?.cluster !== activeCluster
  const configuredVm = vmFromConfig(config.data?.values.lua_vm_type ?? state.data?.vm)
  const jitInstalled = install.data?.installed ?? true
  const requestedVm: Vm = vmSelection ?? configuredVm
  // 未安装 JIT：控件停在原生，启动也按原生执行。
  const vm: Vm = jitInstalled ? requestedVm : 'puc'
  const uptime = formatUptime(state.data?.uptime_s ?? 0)
  const runId = state.data?.run_id ?? 0
  const metrics = useMetricsQuery(600, runId, running)
  const system = useQuery({
    queryKey: ['system'],
    queryFn: ({ signal }) => api.system(signal),
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    retry: false,
  })
  const samples = metrics.data?.samples
  const latestSample = samples && samples.length > 0 ? samples[samples.length - 1] : null
  const memTotalKb = system.data?.mem_total_kb ?? 0
  const runningShards = Object.keys(state.data?.pids ?? {})
  // master 未运行时其它 shard 不能单独启动；master 运行中时可向当前实例追加。
  const masterRunning = shards.some(
    (shard) => shard.is_master && runningShards.includes(shard.name),
  )

  /** 运行中 shard 取最新一条指标样本；未运行 / 无样本按 0 处理。 */
  function shardMemory(name: string) {
    if (!running || !state.data?.pids?.[name]) return { kb: 0, mb: 0, percent: 0 }
    const sample = latestSample?.shards?.find((item) => item.name === name)
    const kb = sample?.rss_kb ?? 0
    return {
      kb,
      mb: kb / 1024,
      percent: memTotalKb > 0 ? (kb / memTotalKb) * 100 : 0,
    }
  }

  useEffect(() => {
    if (install.isSuccess && !jitInstalled && configuredVm === 'jit' && !jitMissingNotified.current) {
      jitMissingNotified.current = true
      toast.warn('JIT 未安装，已切换到原生')
    }
  }, [install.isSuccess, jitInstalled, configuredVm])

  const filteredSaves = useMemo(() => {
    const query = saveSearch.trim().toLowerCase()
    return [...(savesQuery.data ?? [])]
      .sort((left, right) => left.cluster.localeCompare(right.cluster))
      .filter((save) => !query || save.cluster.toLowerCase().includes(query))
  }, [savesQuery.data, saveSearch])

  async function refreshAll() {
    await queryClient.invalidateQueries()
  }

  type StartVars = { vm: Vm; shards: string[] }
  const start = useMutation({
    mutationFn: (vars: StartVars) => api.start({ vm: vars.vm, shards: vars.shards }),
    onSuccess: async (result) => {
      setActionError(null)
      toast.success(`已启动 ${result.cluster}（vm=${result.vm}）`)
      await refreshAll()
    },
    onError: (error) => setActionError(describeError(error)),
  })

  type VmSaveVars = { next: Vm; previous: Vm }
  const saveVm = useMutation({
    mutationFn: ({ next }: VmSaveVars) => api.putConfig({ lua_vm_type: next }),
    onSuccess: (result, { next }) => {
      setVmSelection(next)
      queryClient.setQueryData<ConfigValuesResponse>(['config'], (old) =>
        old ? { ...old, values: { ...old.values, lua_vm_type: next } } : old,
      )
      if (state.data?.running && result.restart_required) {
        toast.warn('已保存，重启后生效')
      }
    },
    onError: (error, { previous }) => {
      setVmSelection(previous)
      toast.error(error instanceof ApiError ? error.message : describeError(error))
    },
    onSettled: () => {
      vmSaving.current = false
    },
  })

  function selectVm(next: Vm) {
    if (next === 'jit' && !jitInstalled) return
    if (next === vm || saveVm.isPending || vmSaving.current) return
    const previous = vm
    vmSaving.current = true
    setVmSelection(next)
    saveVm.mutate({ next, previous })
  }

  const stop = useMutation({
    mutationFn: () =>
      api.stop({
        shards: Object.keys(state.data?.pids ?? {}),
        graceful: true,
        timeout_s: 10,
      }),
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

  const stopShard = useMutation({
    mutationFn: (shard: string) =>
      api.stop({ shards: [shard], graceful: true, timeout_s: 10 }),
    onSuccess: async (_result, shard) => {
      setActionError(null)
      toast.success(`已请求停止 ${shard}`)
      await refreshAll()
    },
    onError: (error) => setActionError(describeError(error)),
  })
  const busy = start.isPending || stop.isPending || stopShard.isPending

  const apply = useMutation({
    mutationFn: (cluster: string) => api.applySave(cluster),
    onSuccess: async (result) => {
      setApplyError(null)
      setSaveDialogOpen(false)
      setApplyNotice({
        tone: result.restart_required ? 'warn' : 'success',
        text: result.restart_required
          ? `已应用 ${result.active_cluster}：运行中，先停止再启动才生效。`
          : `已应用 ${result.active_cluster}。`,
      })
      toast.success(`已应用存档 ${result.active_cluster}`)
      await refreshAll()
    },
    onError: (error) => {
      const message = describeError(error)
      setApplyError(error instanceof ApiError ? `${error.status} · ${message}` : message)
    },
  })

  function openSaveDialog() {
    setSaveDialogOpen(true)
    setApplyError(null)
    void savesQuery.refetch()
  }

  return (
    <>
      <Card
        glow={false}
        enterIndex={enterIndex}
        className={cn(
          'flex h-full min-h-0 min-w-0 flex-col overflow-hidden',
          saveCardClassName,
        )}
      >
        <CardHeader
          title="当前存档"
          subtitle={connectInfo?.cluster ?? activeCluster ?? undefined}
        />
        <div className="scroll-slim flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto p-3">
          {connectInfo ? (
            <>
              <div className="flex min-w-0 items-center gap-2">
                <span className="shrink-0 text-xs text-faint">世界名</span>
                <span className="min-w-0 truncate text-sm text-ink" title={connectInfo.world_name}>
                  {connectInfo.world_name}
                </span>
              </div>
              <div className="flex min-w-0 items-center gap-2">
                <span className="shrink-0 text-xs text-faint">连接命令</span>
                <code
                  className="min-w-0 flex-1 truncate font-mono text-sm text-ink"
                  title={connectInfo.command}
                >
                  {connectInfo.command}
                </code>
                <IconButton
                  label={copied ? '已复制' : '复制连接命令'}
                  onClick={() => void copyConnectCommand()}
                >
                  {copied ? <CheckIcon size={14} /> : <CopyIcon size={14} />}
                </IconButton>
              </div>
              <div className="flex min-w-0 items-center gap-2">
                <span className="shrink-0 text-xs text-faint">最大玩家数</span>
                <span className="text-sm text-ink">{connectInfo.max_players}</span>
              </div>
            </>
          ) : null}
          <Button
            size="sm"
            variant="secondary"
            icon={<ArchiveIcon size={13} />}
            onClick={openSaveDialog}
            disabled={busy}
          >
            选择存档
          </Button>
        </div>
      </Card>

      <Card
        glow={false}
        enterIndex={enterIndex}
        className={cn(
          'flex h-full min-h-0 min-w-0 flex-col overflow-hidden',
          panelCardClassName,
        )}
      >
      <CardHeader
        title={
          <span className="inline-flex items-center gap-2">
            <PowerIcon size={15} className="text-faint" />
            启停控制台
          </span>
        }
        subtitle="启动使用已应用的存档；同一时刻只允许一个受控实例。"
        aside={
          <SegmentedTabs
            ariaLabel="选择启动 VM"
            items={[
              {
                value: 'jit',
                label: jitInstalled ? 'JIT' : 'JIT(未安装)',
                disabled: !jitInstalled,
              },
              { value: 'puc', label: '原生' },
            ]}
            value={vm}
            disabled={saveVm.isPending || config.isPending}
            onChange={(next) => selectVm(next as Vm)}
          />
        }
      />

      <div className="scroll-slim flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto px-3 pt-3 pb-0">
        <ToastOnChange message={actionError} />
        {applyNotice ? (
          <div
            className={
              applyNotice.tone === 'warn'
                ? 'rounded-lg border border-warn/35 border-l-[3px] px-3 py-2 text-sm text-ink'
                : 'rounded-lg border border-success/35 border-l-[3px] px-3 py-2 text-sm text-ink'
            }
          >
            {applyNotice.text}
          </div>
        ) : null}
        {restartPending ? (
          <div className="rounded-lg border border-warn/35 border-l-[3px] px-3 py-2 text-sm text-ink">
            已应用 <span className="font-mono">{activeCluster}</span>，但当前实例仍在{' '}
            <span className="font-mono">{state.data?.cluster}</span> 上运行；需先停止再启动。
          </div>
        ) : null}

        <div className="scroll-slim max-h-24 w-full shrink-0 divide-y divide-line/70 overflow-y-auto">
          {shards.length === 0 ? (
            <span className="text-xs text-faint">先选择一个存档，才会出现 shard 列表。</span>
          ) : (
            shards.map((shard) => {
              const shardRunning = runningShards.includes(shard.name)
              const memory = shardMemory(shard.name)
              const percent = Number.isFinite(memory.percent) ? memory.percent : 0
              const width = Math.min(100, Math.max(0, percent))
              const baseDisabled = !activeCluster || loading || busy
              const inlineDisabled = shardRunning
                ? baseDisabled
                : shard.is_master
                  ? baseDisabled || running
                  : baseDisabled || !masterRunning
              const shardPending = shardRunning
                ? (stopShard.isPending && stopShard.variables === shard.name) || stop.isPending
                : start.isPending &&
                  start.variables?.shards.length === 1 &&
                  start.variables.shards[0] === shard.name
              return (
                <div
                  key={shard.name}
                  className="grid min-w-0 grid-cols-[7rem_minmax(0,1fr)_4.5rem] items-center gap-3 py-1"
                >
                  <div className="flex min-w-0 items-center gap-1.5">
                    <span
                      className="truncate font-mono text-sm leading-7 text-ink"
                      title={shard.name}
                    >
                      {shard.name}
                    </span>
                    {shard.is_master ? <Badge tone="neutral">master</Badge> : null}
                  </div>
                  <div className="flex min-w-0 items-center gap-2">
                    <div
                      className="flex h-7 min-w-0 flex-1 items-center"
                      role="progressbar"
                      aria-label={`${shard.name} 内存使用`}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={Math.round(percent)}
                    >
                      <div className="h-1.5 w-full overflow-hidden rounded-full bg-hover/70">
                        <div
                          className="h-full rounded-full bg-accent"
                          style={{ width: `${width}%` }}
                        />
                      </div>
                    </div>
                    <span className="tnum w-[7.5rem] shrink-0 text-xs leading-7 whitespace-nowrap text-faint">
                      {memory.kb > 0 ? memory.mb.toFixed(1) : '0'} MB ·{' '}
                      {memory.kb > 0 ? percent.toFixed(1) : '0'}%
                    </span>
                  </div>
                  <Button
                    size="sm"
                    variant="secondary"
                    loading={shardPending}
                    disabled={inlineDisabled}
                    onClick={() => {
                      if (shardRunning) {
                        if (shard.is_master) setConfirmStop(true)
                        else stopShard.mutate(shard.name)
                      } else {
                        start.mutate({ vm, shards: [shard.name] })
                      }
                    }}
                    className="w-full"
                  >
                    {shardRunning ? '停止' : '启动'}
                  </Button>
                </div>
              )
            })
          )}
        </div>

        {state.isPending ? <LoadingBlock label="读取实例状态…" /> : null}
      </div>

      <div className="mt-2.5 flex shrink-0 flex-wrap items-center gap-2.5 overflow-hidden px-3 pt-0 pb-3">
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span
            className="truncate text-xs text-faint"
            title={Object.entries(state.data?.pids ?? {})
              .map(([name, pid]) => `${name}:${pid}`)
              .join('  ')}
          >
            PIDs：
            {Object.keys(state.data?.pids ?? {}).length > 0
              ? Object.entries(state.data?.pids ?? {})
                  .map(([name, pid]) => `${name}:${pid}`)
                  .join('  ')
              : '—'}
          </span>
          <span className="tnum text-xs text-faint">
            shard {runningShards.length}/{shards.length}
          </span>
        </div>
        {!activeCluster && !loading ? (
          <span className="text-xs text-faint">启动按钮已禁用：先选择存档。</span>
        ) : null}
        <div className="ml-auto shrink-0">
          <StartGlow active={running && effects.motionEnabled}>
            <Button
              variant={running ? 'danger' : 'primary'}
              icon={running ? <StopIcon size={13} /> : <PlayIcon size={13} />}
              loading={running ? stop.isPending : start.isPending}
              disabled={busy || (!running && (!activeCluster || shards.length === 0 || loading))}
              onClick={() => {
                if (running) setConfirmStop(true)
                else start.mutate({ vm, shards: shards.map((shard) => shard.name) })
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
                '启动全部世界'
              )}
            </Button>
          </StartGlow>
        </div>
      </div>

      <Dialog
        open={saveDialogOpen}
        onClose={() => setSaveDialogOpen(false)}
        title="选择存档"
        footer={
          <Button variant="ghost" onClick={() => setSaveDialogOpen(false)}>
            关闭
          </Button>
        }
      >
        <div className="flex flex-col gap-2">
          <ToastOnChange message={applyError} />
          <TextInput
            value={saveSearch}
            placeholder="搜索 cluster…"
            onChange={(event) => setSaveSearch(event.target.value)}
          />
          {savesQuery.isPending ? (
            <SkeletonRows rows={5} />
          ) : filteredSaves.length === 0 ? (
            <EmptyState
              icon={<ArchiveIcon size={32} />}
              title={saveSearch ? '没有匹配的存档' : '没有存档'}
              description="检查 dstjit serve --saves-root 是否指向包含 Cluster_* 的目录。"
            />
          ) : (
            <div className="scroll-slim flex max-h-[52vh] flex-col gap-1.5 overflow-y-auto">
              {filteredSaves.map((save) => (
                <div
                  key={save.cluster}
                  className="flex items-center gap-2 rounded-lg border border-line px-3 py-2"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate font-mono text-sm text-ink">{save.cluster}</span>
                      {save.active ? <Badge tone="success">ACTIVE</Badge> : null}
                      {save.running ? <Badge tone="info">RUNNING</Badge> : null}
                    </div>
                    <p className="mt-0.5 text-xs text-faint">
                      {save.shards.map((shard) => shard.name).join(' + ') || '无 shard'} ·{' '}
                      {formatMB(save.size_mb)} · {formatUnixTime(save.mtime)}
                    </p>
                  </div>
                  <Button
                    size="sm"
                    variant={save.active ? 'ghost' : 'secondary'}
                    disabled={save.active || apply.isPending}
                    loading={apply.isPending && apply.variables === save.cluster}
                    onClick={() => apply.mutate(save.cluster)}
                  >
                    {save.active ? '已应用' : '应用'}
                  </Button>
                </div>
              ))}
            </div>
          )}
        </div>
      </Dialog>

      <Dialog
        open={confirmStop}
        onClose={() => {
          if (!stop.isPending) setConfirmStop(false)
        }}
        title="确认停止实例"
        description="会向选中的 shard 发 SIGTERM，超时后 SIGKILL。"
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
        </p>
        <p className="mt-1 text-sm text-muted">
          将停止：<span className="font-mono text-ink">{runningShards.join(', ') || '—'}</span>
        </p>
      </Dialog>
      </Card>
    </>
  )
}
