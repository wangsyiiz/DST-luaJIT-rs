import { createContext, useContext } from 'react'
import type { ConsoleShard } from '../../lib/api/types'

export type ShardSelectionValue = {
  activeCluster: string | null
  shards: ConsoleShard[]
  selected: string[]
  /** 当前用于日志 / tick 图表的 shard（单选，跟随日志 tab）。 */
  activeShard: string | null
  loading: boolean
  toggle: (name: string) => void
  selectAll: () => void
  setActiveShard: (name: string) => void
}

export const ShardSelectionContext = createContext<ShardSelectionValue | null>(null)

export function useShardSelection(): ShardSelectionValue {
  const value = useContext(ShardSelectionContext)
  if (!value) throw new Error('useShardSelection must be used inside ShardSelectionProvider')
  return value
}
