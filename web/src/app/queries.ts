import { useQuery } from '@tanstack/react-query'
import { ApiError } from '../lib/api/client'
import { api } from '../lib/api/endpoints'
import type { SaveEntry } from '../lib/api/types'

export function useStateQuery() {
  return useQuery({
    queryKey: ['state'],
    queryFn: ({ signal }) => api.state(signal),
    refetchInterval: 1000,
  })
}

/** `runId` 进入 key：新一轮运行没有旧缓存，重启后先空态再画新曲线。 */
export function useMetricsQuery(window = 600, runId = 0, running = false) {
  return useQuery({
    queryKey: ['metrics', window, runId],
    queryFn: ({ signal }) => api.metrics(window, signal),
    // 停服后不再轮询，保留最后一轮数据；start 后恢复 1s 轮询。
    refetchInterval: running ? 1000 : false,
  })
}

/**
 * `/api/tick`：与 logs / console-shards 同频 2s。
 * 探针关闭（state 或响应 `enabled:false`）时降级为 30s 重试，不新增更高频请求。
 */
export function useTickQuery(
  shard: string | null,
  running: boolean,
  probeOn: boolean,
  runId = 0,
) {
  return useQuery({
    queryKey: ['tick', shard, runId],
    queryFn: ({ signal }) => api.tick(shard, signal),
    // 停止后不再轮询，但保留（或加载一次）最后一轮的 tick 曲线。
    enabled: shard !== null && (running || runId > 0),
    refetchInterval: (query) => {
      if (!running) return false
      return !probeOn || query.state.data?.enabled === false ? 30000 : 2000
    },
  })
}

export function useSavesQuery() {
  return useQuery({
    queryKey: ['saves'],
    queryFn: ({ signal }) => api.saves(signal),
  })
}

/** 未应用存档时 `/api/saves/active` 返回 404；这里把它转成 null，不当错误。 */
export function useActiveSaveQuery() {
  return useQuery({
    queryKey: ['saves', 'active'],
    queryFn: async ({ signal }) => {
      try {
        const result = await api.activeSave(signal)
        return result.cluster
      } catch (error) {
        if (error instanceof ApiError && error.status === 404) return null
        throw error
      }
    },
  })
}

export function useLogsQuery(shard: string | null, lines = 200, enabled = true) {
  return useQuery({
    queryKey: ['logs', shard, lines],
    queryFn: ({ signal }) => api.logs(shard ?? '', lines, signal),
    enabled: shard !== null && enabled,
    refetchInterval: enabled ? 2000 : false,
  })
}

export function useStructuredLogsQuery(shard: string | null, enabled = true) {
  return useQuery({
    queryKey: ['logs', 'structured', shard],
    queryFn: ({ signal }) => api.logsStructured(shard ?? '', signal),
    enabled: shard !== null && enabled,
    refetchInterval: (query) => {
      if (!enabled) return false
      return query.state.data?.file.has_more ? 300 : 2000
    },
  })
}

export function useLogRangeQuery(
  shard: string | null,
  start: number,
  count: number,
  enabled = true,
) {
  return useQuery({
    queryKey: ['logs', 'range', shard, start, count],
    queryFn: ({ signal }) => api.logsRange(shard ?? '', start, count, signal),
    enabled: shard !== null && enabled && start > 0,
    staleTime: 2000,
  })
}

export function useConsoleShardsQuery() {
  return useQuery({
    queryKey: ['console-shards'],
    queryFn: ({ signal }) => api.consoleShards(signal),
    refetchInterval: 2000,
  })
}

export function useConfigQuery() {
  return useQuery({
    queryKey: ['config'],
    queryFn: ({ signal }) => api.config(signal),
  })
}

/**
 * `/api/install`：只在页面加载/进入监控页时读一次。
 * 不轮询；装/卸后由用户自己刷新页面看到变化。
 */
export function useInstallQuery() {
  return useQuery({
    queryKey: ['install'],
    queryFn: ({ signal }) => api.install(false, signal),
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    retry: false,
  })
}

export function activeSaveEntry(saves: SaveEntry[] | undefined): SaveEntry | null {
  if (!saves) return null
  return saves.find((save) => save.active) ?? null
}

/** shard 名单：优先当前实例的 pids，其次已应用存档的 shards。 */
export function shardNames(
  saves: SaveEntry[] | undefined,
  runningPids: Record<string, number> | undefined,
  activeCluster: string | null,
): string[] {
  const pidNames = Object.keys(runningPids ?? {})
  if (pidNames.length > 0) return pidNames
  const active = saves?.find((save) => save.cluster === activeCluster)
  return active?.shards.map((shard) => shard.name) ?? []
}
