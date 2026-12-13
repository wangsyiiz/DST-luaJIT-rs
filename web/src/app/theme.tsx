import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { ThemeContext, type ThemeContextValue, type ThemeMode } from './theme-context'

const THEME_KEY = 'dstjit.theme'

function readMode(): ThemeMode {
  try {
    const value = localStorage.getItem(THEME_KEY)
    if (value === 'light' || value === 'dark' || value === 'system') return value
  } catch {
    // ignore
  }
  // 没有保存过偏好时默认暗色，不跟随系统。
  return 'dark'
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [mode, setMode] = useState<ThemeMode>(readMode)

  useEffect(() => {
    document.documentElement.dataset.theme = mode
    try {
      // 显式选「系统」也要落盘，否则下次启动会被当成未保存偏好而回到暗色。
      localStorage.setItem(THEME_KEY, mode)
    } catch {
      // ignore
    }
  }, [mode])

  const value = useMemo<ThemeContextValue>(
    () => ({
      mode,
      setMode,
      cycle: () =>
        setMode((current) =>
          current === 'system' ? 'light' : current === 'light' ? 'dark' : 'system',
        ),
    }),
    [mode],
  )

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>
}
