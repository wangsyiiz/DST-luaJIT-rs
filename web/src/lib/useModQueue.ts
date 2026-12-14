import { useEffect, useRef } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { api } from './api/endpoints'
import type { ModQueueAction, ModQueueResponse } from './api/types'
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
  const previousActive = useRef(false)
  const previousStats = useRef({ done: 0, failed: 0 })

  const data = query.data
  const active = Boolean(data?.running) || (data?.pending.length ?? 0) > 0
  const stats = data?.stats ?? { done: 0, failed: 0 }
  const doneCount = stats.done
  const failedCount = stats.failed

  useEffect(() => {
    if (previousActive.current && !active) {
      const done = doneCount - previousStats.current.done
      const failed = failedCount - previousStats.current.failed
      if (done > 0 || failed > 0) {
        toast.success(`模组处理完成：成功 ${done} / 失败 ${failed}`)
        void queryClient.invalidateQueries({ queryKey: ['mods'] })
        void queryClient.invalidateQueries({ queryKey: ['save-mods'] })
        void queryClient.invalidateQueries({ queryKey: ['save-mod-updates'] })
      }
    }
    previousActive.current = active
    previousStats.current = { done: doneCount, failed: failedCount }
  }, [active, doneCount, failedCount, queryClient])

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
  if (!queue || queued <= 0) return queue
  const active = new Set<string>()
  if (queue.running) active.add(normalizeQueueId(queue.running.id))
  for (const item of queue.pending) active.add(normalizeQueueId(item.id))
  const added = ids
    .map(normalizeQueueId)
    .filter((id) => !active.has(id))
    .slice(0, queued)
    .map((id) => ({ id, action }))
  if (added.length === 0) return queue
  return { ...queue, pending: [...queue.pending, ...added] }
}

/** 存档 modoverrides 用 `workshop-<id>`，服务端队列统一存归一化后的数字 id。 */
function normalizeQueueId(id: string): string {
  return id.startsWith('workshop-') ? id.slice('workshop-'.length) : id
}
