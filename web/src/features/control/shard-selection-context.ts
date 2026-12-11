import { createContext, useContext } from 'react'
import type { ConsoleShard } from '../../lib/api/types'

export type ShardSelectionValue = {
  activeCluster: string | null
  shards: ConsoleShard[]
  selected: string[]
  loading: boolean
  toggle: (name: string) => void
  selectAll: () => void
}

export const ShardSelectionContext = createContext<ShardSelectionValue | null>(null)

export function useShardSelection(): ShardSelectionValue {
  const value = useContext(ShardSelectionContext)
  if (!value) throw new Error('useShardSelection must be used inside ShardSelectionProvider')
  return value
}
