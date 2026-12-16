import { useEffect, useRef } from 'react'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { api } from './api/endpoints'
import type {
  ModQueueAction,
  ModQueueRecent,
  ModQueueResponse,
  ModsResponse,
  SaveModsResponse,
} from './api/types'
import { toast } from '../components/ui/toast'

export type ModQueueEntry = {
  action: ModQueueAction
  state: 'running' | 'pending'
  percent: number | null
}

export function useModQueue() {
  const queryClient = useQueryClient()
  const query = useQuery({
    queryKey: ['mod-queue'],
    queryFn: ({ signal }) => api.modQueue(signal),
    refetchInterval: 1000,
  })
  const initialized = useRef(false)
  const previousActive = useRef(false)
  const previousRemaining = useRef(0)
  const previousStats = useRef({ done: 0, failed: 0 })
  const seenRecent = useRef<Set<string>>(new Set())

  const data = query.data

  useEffect(() => {
    if (!data) return
    const active = Boolean(data.running) || data.pending.length > 0
    const remaining = (data.running ? 1 : 0) + data.pending.length
    const stats = data.stats ?? { done: 0, failed: 0 }
    const recent = data.recent ?? []

    if (!initialized.current) {
      initialized.current = true
      previousActive.current = active
      previousRemaining.current = remaining
      previousStats.current = { done: stats.done, failed: stats.failed }
      seenRecent.current = new Set(recent.map(recentKey))
      return
    }

    const doneDelta = Math.max(0, stats.done - previousStats.current.done)
    const failedDelta = Math.max(0, stats.failed - previousStats.current.failed)
    const newRecent: ModQueueRecent[] = []
    for (const entry of recent) {
      const key = recentKey(entry)
      if (seenRecent.current.has(key)) continue
      seenRecent.current.add(key)
      newRecent.push(entry)
    }
    // recent 最多保留 50 条；缓存过大时按当前快照重建，避免无限增长。
    if (seenRecent.current.size > 200) {
      seenRecent.current = new Set(recent.map(recentKey))
    }

    const transitionedToIdle = previousActive.current && !active
    const droppedRemaining = previousRemaining.current > 0 && remaining === 0
    const completed =
      newRecent.length > 0 ||
      doneDelta > 0 ||
      failedDelta > 0 ||
      (transitionedToIdle && droppedRemaining)

    if (completed) {
      void queryClient.invalidateQueries({ queryKey: ['mods'] })
      void queryClient.invalidateQueries({ queryKey: ['save-mods'] })
      void queryClient.invalidateQueries({ queryKey: ['save-mod-updates'] })

      // recent 按时间倒序；翻回正序便于提示。
      const chronological = [...newRecent].reverse()
      const okCount =
        doneDelta > 0 ? doneDelta : chronological.filter((entry) => entry.state === 'succeeded').length
      const failCount =
        failedDelta > 0
          ? failedDelta
          : chronological.filter((entry) => entry.state === 'failed').length
      const total = okCount + failCount

      if (total === 1 && chronological.length === 1) {
        const entry = chronological[0]
        const label = resolveModLabel(queryClient, entry.id)
        if (entry.state === 'succeeded') {
          toast.success(`已${actionLabel(entry.action)} ${label}`)
        } else {
          toast.error(`${actionLabel(entry.action)}失败：${label}${errorSuffix(entry.error)}`)
        }
      } else if (total > 1 || chronological.length > 1) {
        toast.success(`模组处理完成：成功 ${okCount} / 失败 ${failCount}`)
      } else if (doneDelta > 0 || failedDelta > 0) {
        // recent 缺失（例如超过历史上限）时仍按 stats 增量提示。
        toast.success(`模组处理完成：成功 ${doneDelta} / 失败 ${failedDelta}`)
      }
    }

    previousActive.current = active
    previousRemaining.current = remaining
    previousStats.current = { done: stats.done, failed: stats.failed }
  }, [data, queryClient])

  return query
}

export function queueEntryFor(
  queue: ModQueueResponse | undefined,
  id: string,
): ModQueueEntry | null {
  if (!queue) return null
  const target = normalizeQueueId(id)
  if (queue.running && normalizeQueueId(queue.running.id) === target) {
    return {
      action: queue.running.action,
      state: 'running',
      percent: queue.running.percent,
    }
  }
  const pending = queue.pending.find((item) => normalizeQueueId(item.id) === target)
  if (pending) {
    return { action: pending.action, state: 'pending', percent: null }
  }
  return null
}

/** 入队成功后立刻把任务并入本地队列快照，等待 `/api/mods/queue` 刷新确认。 */
export function withOptimisticEnqueue(
  queue: ModQueueResponse | undefined,
  action: ModQueueAction,
  ids: string[],
  queued: number,
): ModQueueResponse | undefined {
  if (queued <= 0) return queue
  const base: ModQueueResponse = queue ?? {
    running: null,
    pending: [],
    recent: [],
    stats: { done: 0, failed: 0 },
  }
  const active = new Set<string>()
  if (base.running) active.add(normalizeQueueId(base.running.id))
  for (const item of base.pending) active.add(normalizeQueueId(item.id))
  const added = ids
    .map(normalizeQueueId)
    .filter((id) => !active.has(id))
    .slice(0, queued)
    .map((id) => ({ id, action }))
  if (added.length === 0) return base
  return { ...base, pending: [...base.pending, ...added] }
}

/** 存档 modoverrides 用 `workshop-<id>`，服务端队列统一存归一化后的数字 id。 */
function normalizeQueueId(id: string): string {
  return id.startsWith('workshop-') ? id.slice('workshop-'.length) : id
}

function recentKey(entry: ModQueueRecent): string {
  return `${entry.id}|${entry.action}|${entry.state}|${entry.ended_at}`
}

function actionLabel(action: ModQueueAction): string {
  return action === 'download' ? '下载' : '更新'
}

function errorSuffix(error: string | null): string {
  return error ? `：${error}` : ''
}

/** 从已缓存的模组列表 / 存档模组列表中找名字；找不到时回退到 id。 */
function resolveModLabel(queryClient: QueryClient, id: string): string {
  const target = normalizeQueueId(id)
  for (const [, data] of queryClient.getQueriesData<ModsResponse>({ queryKey: ['mods'] })) {
    const found = data?.mods?.find((mod) => normalizeQueueId(mod.id) === target)
    if (found) return found.name || found.id
  }
  for (const [, data] of queryClient.getQueriesData<SaveModsResponse>({
    queryKey: ['save-mods'],
  })) {
    const raw = data?.mods
    if (!raw) continue
    if (Array.isArray(raw)) {
      const found = raw.find((mod) => normalizeQueueId(String(mod.id)) === target)
      if (found) return found.name || String(found.id)
    } else {
      for (const [modId, mod] of Object.entries(raw)) {
        if (normalizeQueueId(modId) === target) return mod.name || modId
      }
    }
  }
  return id
}
