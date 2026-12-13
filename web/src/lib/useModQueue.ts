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
  if (queue.running?.id === id) {
    return {
      action: queue.running.action,
      state: 'running',
      percent: queue.running.percent,
    }
  }
  const pending = queue.pending.find((item) => item.id === id)
  if (pending) {
    return { action: pending.action, state: 'pending', percent: null }
  }
  return null
}
