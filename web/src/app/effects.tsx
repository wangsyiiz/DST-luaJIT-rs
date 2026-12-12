/* oxlint-disable react/only-export-components */
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react'

const KEY = 'dstjit.effects'

type EffectsValue = {
  enabled: boolean
  motionEnabled: boolean
  setEnabled: (value: boolean) => void
}

const EffectsContext = createContext<EffectsValue | null>(null)

function readEnabled(): boolean {
  try {
    return localStorage.getItem(KEY) !== '0'
  } catch {
    return true
  }
}

export function EffectsProvider({ children }: { children: ReactNode }) {
  const [enabled, setEnabledState] = useState(readEnabled)
  const [reduced, setReduced] = useState(
    () => typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches,
  )

  useEffect(() => {
    const media = window.matchMedia('(prefers-reduced-motion: reduce)')
    const update = () => setReduced(media.matches)
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
  }, [])

  const value = useMemo<EffectsValue>(
    () => ({
      enabled,
      motionEnabled: enabled && !reduced,
      setEnabled: (next) => {
        setEnabledState(next)
        try {
          localStorage.setItem(KEY, next ? '1' : '0')
        } catch {
          // ignore
        }
      },
    }),
    [enabled, reduced],
  )

  return <EffectsContext.Provider value={value}>{children}</EffectsContext.Provider>
}

export function useEffects(): EffectsValue {
  const value = useContext(EffectsContext)
  if (!value) throw new Error('useEffects must be used inside EffectsProvider')
  return value
}
