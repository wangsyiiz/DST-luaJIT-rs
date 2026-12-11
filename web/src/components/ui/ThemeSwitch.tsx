import { useTheme } from '../../app/theme-context'
import SquishSwitch from '../rb/SquishSwitch'

/**
 * SquishSwitch 是二态组件；这里组合两个开关保留 system / light / dark：
 *  - 系统开 => system（深色开关 disabled）
 *  - 系统关 + 深色关 => light
 *  - 系统关 + 深色开 => dark
 */
export function ThemeSwitch() {
  const theme = useTheme()
  const system = theme.mode === 'system'
  const dark = theme.mode === 'dark'
  const common = {
    width: 34,
    height: 18,
    radius: 9,
    speed: 45,
    stretch: 18,
    hoverScale: 1.05,
    trackColor: 'var(--hover)',
    trackOnColor: 'var(--accent)',
    thumbColor: 'var(--surface)',
    thumbOnColor: 'var(--accent-contrast)',
    className: 'rb-theme-switch',
  } as const

  return (
    <div role="group" aria-label="主题（跟随系统 / 浅色 / 深色）" className="flex items-center gap-2">
      <span className="text-[10px] whitespace-nowrap text-faint">系统</span>
      <SquishSwitch
        {...common}
        checked={system}
        onChange={(on) => theme.setMode(on ? 'system' : 'light')}
        ariaLabel="跟随系统主题"
      />
      <span className="text-[10px] whitespace-nowrap text-faint">深色</span>
      <SquishSwitch
        {...common}
        checked={dark}
        disabled={system}
        onChange={(on) => theme.setMode(on ? 'dark' : 'light')}
        ariaLabel="深色主题"
      />
    </div>
  )
}
