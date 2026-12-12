/* oxlint-disable react/only-export-components */
import { createContext, useContext, useMemo, useState, type ReactNode } from 'react'

const KEY = 'dstjit.cursorfx'

type CursorFxValue = {
  enabled: boolean
  setEnabled: (value: boolean) => void
}

const CursorFxContext = createContext<CursorFxValue | null>(null)

function readEnabled(): boolean {
  try {
    return localStorage.getItem(KEY) !== '0'
  } catch {
    return true
  }
}

/** 只控制 SplashCursor 光标特效；与全局「动效」开关相互独立。 */
export function CursorFxProvider({ children }: { children: ReactNode }) {
  const [enabled, setEnabledState] = useState(readEnabled)
  const value = useMemo<CursorFxValue>(
    () => ({
      enabled,
      setEnabled: (next) => {
        setEnabledState(next)
        try {
          localStorage.setItem(KEY, next ? '1' : '0')
        } catch {
          // ignore
        }
      },
    }),
    [enabled],
  )
  return <CursorFxContext.Provider value={value}>{children}</CursorFxContext.Provider>
}

export function useCursorFx(): CursorFxValue {
  const value = useContext(CursorFxContext)
  if (!value) throw new Error('useCursorFx must be used inside CursorFxProvider')
  return value
}
