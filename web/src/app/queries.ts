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

export function useMetricsQuery(window = 600) {
  return useQuery({
    queryKey: ['metrics', window],
    queryFn: ({ signal }) => api.metrics(window, signal),
    refetchInterval: 1000,
  })
}

/**
 * `/api/tick`：与 logs / console-shards 同频 2s。
 * 探针关闭（state 或响应 `enabled:false`）时降级为 30s 重试，不新增更高频请求。
 */
export function useTickQuery(shard: string | null, running: boolean, probeOn: boolean) {
  return useQuery({
    queryKey: ['tick', shard],
    queryFn: ({ signal }) => api.tick(shard, signal),
    enabled: shard !== null && running,
    refetchInterval: (query) =>
      !probeOn || query.state.data?.enabled === false ? 30000 : 2000,
  })
}

export function useSavesQuery() {
  return useQuery({
    queryKey: ['saves'],
    queryFn: ({ signal }) => api.saves(signal),
    refetchInterval: 5000,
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
    refetchInterval: 5000,
  })
}

export function useLogsQuery(shard: string | null, lines = 200) {
  return useQuery({
    queryKey: ['logs', shard, lines],
    queryFn: ({ signal }) => api.logs(shard ?? '', lines, signal),
    enabled: shard !== null,
    refetchInterval: 2000,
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
