import { useTheme, type ThemeMode } from '../../app/theme-context'
import { LaptopIcon, MoonIcon, SunIcon } from '../icons'
import { cn } from '../../lib/format'

const MODES: Array<{ mode: ThemeMode; label: string; Icon: typeof SunIcon }> = [
  { mode: 'system', label: '跟随系统', Icon: LaptopIcon },
  { mode: 'light', label: '浅色', Icon: SunIcon },
  { mode: 'dark', label: '深色', Icon: MoonIcon },
]

/** 三段 switch：轨道 + 滑动块，不是点击循环的图标按钮。 */
export function ThemeSwitch() {
  const theme = useTheme()
  const index = Math.max(
    0,
    MODES.findIndex((item) => item.mode === theme.mode),
  )

  return (
    <div
      role="radiogroup"
      aria-label="主题（跟随系统 / 浅色 / 深色）"
      className="relative inline-flex h-7 items-center rounded-full border border-line bg-transparent p-0.5"
    >
      <span
        aria-hidden="true"
        className="pointer-events-none absolute top-0.5 left-0.5 size-[22px] rounded-full bg-accent transition-transform duration-150"
        style={{ transform: `translateX(${index * 22}px)` }}
      />
      {MODES.map(({ mode, label, Icon }) => {
        const active = theme.mode === mode
        return (
          <button
            key={mode}
            type="button"
            role="radio"
            aria-checked={active}
            aria-label={label}
            title={label}
            onClick={() => theme.setMode(mode)}
            className={cn(
              'relative z-10 inline-flex size-[22px] items-center justify-center rounded-full transition-colors',
              active ? 'text-on-accent' : 'text-muted hover:text-ink',
            )}
          >
            <Icon size={12} />
          </button>
        )
      })}
    </div>
  )
}
