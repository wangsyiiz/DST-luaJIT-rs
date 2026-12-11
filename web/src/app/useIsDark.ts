import { useTheme } from './theme-context'
import { useMediaQuery } from '../lib/useMediaQuery'

/** 把 system / light / dark 三态收敛成"当前实际是不是深色"。 */
export function useIsDark(): boolean {
  const theme = useTheme()
  const prefersDark = useMediaQuery('(prefers-color-scheme: dark)')
  return theme.mode === 'dark' || (theme.mode === 'system' && prefersDark)
}
