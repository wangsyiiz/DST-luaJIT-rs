import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useConfigQuery, useSavesQuery, useStateQuery } from '../../app/queries'
import {
  ArchiveIcon,
  CheckIcon,
  CopyIcon,
  PlayIcon,
  PowerIcon,
  StopIcon,
} from '../../components/icons'
import { Badge, StatusDot } from '../../components/ui/Badge'
import { Button, IconButton } from '../../components/ui/Button'
import { Card, CardHeader } from '../../components/ui/Card'
import { Dialog } from '../../components/ui/Dialog'
import { Checkbox, TextInput } from '../../components/ui/Field'
import { SegmentedTabs } from '../../components/ui/SegmentedTabs'
import { EmptyState, LoadingBlock, SkeletonRows } from '../../components/ui/State'
import { ToastOnChange } from '../../components/ui/ToastOnChange'
import { toast } from '../../components/ui/toast'
import { ApiError, describeError } from '../../lib/api/client'
import { api } from '../../lib/api/endpoints'
import type { ConfigValuesResponse } from '../../lib/api/types'
import { resolveCssColor } from '../../lib/cssColor'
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
      color={tint.light}
      trailColor={tint.trail}
      theme={dark ? 'dark' : 'light'}
      backgroundColor="transparent"
      borderColor="transparent"
      style={{ padding: 0, margin: 0, background: 'transparent' }}
    >
      {children}
    </StarBorder>
  )
}

export function ControlConsole({ enterIndex = 0 }: { enterIndex?: number }) {
  const queryClient = useQueryClient()
  const effects = useEffects()
  const state = useStateQuery()
  const config = useConfigQuery()
  const savesQuery = useSavesQuery()
  const { activeCluster, shards, selected, toggle, selectAll, loading } = useShardSelection()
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

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  async function copyConnectCommand() {
    if (!connectInfo) return
    try {
      await navigator.clipboard.writeText(connectInfo.command)
      setCopied(true)
      window.clearTimeout(copyTimer.current)
      copyTimer.current = window.setTimeout(() => setCopied(false), 2000)
    } catch {
      toast.error('复制失败')
    }
  }

  const running = state.data?.running ?? false
  const activeEntry = savesQuery.data?.find((save) => save.cluster === activeCluster) ?? null
  const restartPending = running && activeCluster !== null && state.data?.cluster !== activeCluster
  const configuredVm = vmFromConfig(config.data?.values.lua_vm_type ?? state.data?.vm)
  const vm: Vm = vmSelection ?? configuredVm
  const uptime = formatUptime(state.data?.uptime_s ?? 0)

  const filteredSaves = useMemo(() => {
    const query = saveSearch.trim().toLowerCase()
    return [...(savesQuery.data ?? [])]
      .sort((left, right) => left.cluster.localeCompare(right.cluster))
      .filter((save) => !query || save.cluster.toLowerCase().includes(query))
  }, [savesQuery.data, saveSearch])

  async function refreshAll() {
    await queryClient.invalidateQueries()
  }

  const start = useMutation({
    mutationFn: (selectedVm: Vm) => api.start({ vm: selectedVm, shards: selected }),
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
    if (next === vm || saveVm.isPending || vmSaving.current) return
    const previous = vm
    vmSaving.current = true
    setVmSelection(next)
    saveVm.mutate({ next, previous })
  }

  const stop = useMutation({
    mutationFn: () => api.stop({ shards: selected, graceful: true, timeout_s: 10 }),
    onSuccess: async () => {
      setActionError(null)
      setConfirmStop(false)
      toast.success('已请求停止选中 shard')
      await refreshAll()
    },
    onError: (error) => {
      setActionError(describeError(error))
      setConfirmStop(false)
    },
  })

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
    <div
      className={cn(
        'grid h-full min-h-0 items-start gap-3',
        connectInfo
          ? 'grid-rows-[auto_auto] content-start overflow-y-auto min-[1200px]:grid-cols-[minmax(120px,0.6fr)_minmax(0,1.4fr)] min-[1200px]:grid-rows-1 min-[1200px]:content-normal min-[1200px]:overflow-visible'
          : 'grid-rows-1',
      )}
    >
      {connectInfo ? (
        <Card
          glow={false}
          enterIndex={enterIndex}
          className="flex self-start flex-col overflow-hidden"
        >
          <CardHeader title="当前存档" subtitle={connectInfo.cluster} />
          <div className="scroll-slim flex flex-none flex-col gap-2.5 overflow-y-auto p-3">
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
          </div>
        </Card>
      ) : null}

      <Card
        glow={false}
        enterIndex={enterIndex}
        className="flex self-start flex-col overflow-hidden"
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
          <div className="flex items-center gap-2">
            <SegmentedTabs
              ariaLabel="选择启动 VM"
              items={[
                { value: 'jit', label: 'JIT' },
                { value: 'puc', label: 'PUC' },
              ]}
              value={vm}
              disabled={saveVm.isPending || config.isPending}
              onChange={(next) => selectVm(next as Vm)}
            />
            <span className="text-faint">|</span>
            <Badge tone={running ? 'success' : 'neutral'}>
              <StatusDot tone={running ? 'success' : 'neutral'} pulse={running} />
              {running ? 'running' : 'stopped'}
            </Badge>
          </div>
        }
      />

      <div className="scroll-slim flex flex-none flex-col gap-2.5 overflow-y-auto px-3 pt-3 pb-0">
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

        <Card padded radius={8} className="flex flex-wrap items-center gap-3 !rounded-lg !px-3 !py-2.5">
          <span className="grid size-9 shrink-0 place-items-center rounded-lg border border-line text-ink">
            <PowerIcon size={17} />
          </span>
          <div className="min-w-0">
            <p className="text-sm text-muted">
              将以{' '}
              <span className="font-mono text-md font-semibold text-ink">
                {loading && !activeCluster ? '读取中…' : (activeCluster ?? '（未选择存档）')}
              </span>{' '}
              启动
            </p>
            <p className="mt-0.5 truncate text-xs text-faint">
              {activeEntry
                ? `${activeEntry.shards.map((shard) => shard.name).join(' + ')} · ${formatMB(activeEntry.size_mb)}`
                : '启动不带 cluster 参数时，后端只使用 active_cluster'}
            </p>
          </div>

          <div className="ml-auto flex flex-wrap items-center gap-2">
            {activeCluster ? (
              <span className="inline-flex items-center gap-1.5 rounded-md border border-line px-2 py-1 text-sm text-ink">
                <ArchiveIcon size={13} className="text-faint" />
                <span className="font-mono">{activeCluster}</span>
              </span>
            ) : (
              <span className="text-xs text-warn-text">
                {loading ? '读取中…' : '未选择存档'}
              </span>
            )}
            <Button size="sm" variant="secondary" icon={<ArchiveIcon size={13} />} onClick={openSaveDialog}>
              选择存档
            </Button>
          </div>
        </Card>

        <Card padded radius={8} className="flex flex-wrap items-center gap-x-4 gap-y-2 !rounded-lg !px-3 !py-2">
          <span className="text-xs font-medium tracking-wide text-faint uppercase">Shards</span>
          {shards.length === 0 ? (
            <span className="text-xs text-faint">先选择一个存档，才会出现 shard 选项。</span>
          ) : (
            <>
              {shards.map((shard) => (
                <Checkbox
                  key={shard.name}
                  checked={selected.includes(shard.name)}
                  disabled={shard.is_master || loading}
                  onChange={() => toggle(shard.name)}
                  label={
                    <span className="whitespace-nowrap">
                      {shard.name}
                      {shard.is_master ? (
                        <span className="ml-1 text-xs text-faint">master 必选</span>
                      ) : null}
                    </span>
                  }
                />
              ))}
              <Button size="sm" variant="ghost" disabled={loading} onClick={selectAll} className="ml-auto">
                全选
              </Button>
              <span className="text-xs text-faint">
                {selected.length}/{shards.length}
              </span>
            </>
          )}
        </Card>

        {state.isPending ? <LoadingBlock label="读取实例状态…" /> : null}
      </div>

      <div className="mt-2.5 flex shrink-0 flex-wrap items-center gap-2.5 px-3 pt-0 pb-3">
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
        {!activeCluster && !loading ? (
          <span className="text-xs text-faint">启动按钮已禁用：先选择存档。</span>
        ) : null}
        {activeCluster && selected.length === 0 ? (
          <span className="text-xs text-faint">至少选择一个 shard。</span>
        ) : null}
        <div className="ml-auto shrink-0">
          <StartGlow active={running && effects.motionEnabled}>
            <Button
              variant={running ? 'danger' : 'primary'}
              icon={running ? <StopIcon size={13} /> : <PlayIcon size={13} />}
              loading={running ? stop.isPending : start.isPending}
              disabled={!running && (!activeCluster || selected.length === 0 || loading)}
              onClick={() => {
                if (running) setConfirmStop(true)
                else start.mutate(vm)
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
                '启动'
              )}
            </Button>
          </StartGlow>
        </div>
      </div>

      <Dialog
        open={saveDialogOpen}
        onClose={() => setSaveDialogOpen(false)}
        title="选择存档"
        width="lg"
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
          将停止：<span className="font-mono text-ink">{selected.join(', ') || '—'}</span>
        </p>
      </Dialog>
      </Card>
    </div>
  )
}
