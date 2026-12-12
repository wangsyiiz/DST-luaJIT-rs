import { useMemo, useState, type ReactNode } from 'react'
import { useActiveSaveQuery, useConsoleShardsQuery, useSavesQuery } from '../../app/queries'
import type { ConsoleShard } from '../../lib/api/types'
import { ShardSelectionContext } from './shard-selection-context'

export function ShardSelectionProvider({ children }: { children: ReactNode }) {
  const active = useActiveSaveQuery()
  const saves = useSavesQuery()
  const consoleShards = useConsoleShardsQuery()
  const activeCluster = active.data ?? null
  const activeEntry = saves.data?.find((save) => save.cluster === activeCluster) ?? null

  const shards = useMemo<ConsoleShard[]>(() => {
    const fromConsole = consoleShards.data?.shards ?? []
    const raw =
      fromConsole.length > 0
        ? fromConsole
        : (activeEntry?.shards ?? []).map((shard) => ({
            name: shard.name,
            is_master: shard.is_master,
            channel_ready: false,
            log_path: '',
            log_exists: false,
          }))
    return [...raw].sort(
      (left, right) =>
        Number(right.is_master) - Number(left.is_master) || left.name.localeCompare(right.name),
    )
  }, [consoleShards.data, activeEntry])

  const names = useMemo(() => shards.map((shard) => shard.name), [shards])
  const masters = useMemo(
    () => shards.filter((shard) => shard.is_master).map((shard) => shard.name),
    [shards],
  )
  const [selection, setSelection] = useState<{ cluster: string | null; names: string[] }>({
    cluster: null,
    names: [],
  })
  const [view, setView] = useState<{ cluster: string | null; name: string | null }>({
    cluster: null,
    name: null,
  })

  const selected = useMemo(() => {
    const base =
      selection.cluster === activeCluster
        ? selection.names.filter((name) => names.includes(name))
        : names
    return [...new Set([...masters, ...(base.length > 0 ? base : names)])]
  }, [selection, activeCluster, names, masters])

  function toggle(name: string) {
    const shard = shards.find((item) => item.name === name)
    if (!shard || shard.is_master) return
    const current = selected
    const next = current.includes(name)
      ? current.filter((item) => item !== name)
      : [...current, name]
    setSelection({ cluster: activeCluster, names: next })
  }

  function selectAll() {
    setSelection({ cluster: activeCluster, names })
  }

  const visible = useMemo(() => names.filter((name) => selected.includes(name)), [names, selected])
  const activeShard = useMemo(() => {
    const pinned = view.cluster === activeCluster ? view.name : null
    if (pinned && visible.includes(pinned)) return pinned
    return visible[0] ?? null
  }, [view, activeCluster, visible])

  function setActiveShard(name: string) {
    if (names.includes(name)) setView({ cluster: activeCluster, name })
  }

  return (
    <ShardSelectionContext.Provider
      value={{
        activeCluster,
        shards,
        selected,
        activeShard,
        loading: active.isPending || saves.isPending || consoleShards.isPending,
        toggle,
        selectAll,
        setActiveShard,
      }}
    >
      {children}
    </ShardSelectionContext.Provider>
  )
}
