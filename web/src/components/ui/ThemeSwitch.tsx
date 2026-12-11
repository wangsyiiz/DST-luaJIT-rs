import type { ReactNode } from 'react'
import { useTheme, type ThemeMode } from '../../app/theme-context'
import { DisplayIcon, MoonIcon, SunIcon } from '../icons'
import { SegmentedTabs } from './SegmentedTabs'

function ThemeIcon({ label, children }: { label: string; children: ReactNode }) {
  return (
    <span className="inline-flex items-center" title={label}>
      {children}
    </span>
  )
}

/** 顶栏三选一互斥按钮组；复用 RubberSegment，不写死第二套 switch。 */
export function ThemeSwitch() {
  const theme = useTheme()
  return (
    <SegmentedTabs
      ariaLabel="主题"
      items={[
        {
          value: 'system',
          ariaLabel: '跟随系统',
          label: (
            <ThemeIcon label="跟随系统">
              <DisplayIcon size={14} />
            </ThemeIcon>
          ),
        },
        {
          value: 'light',
          ariaLabel: '浅色',
          label: (
            <ThemeIcon label="浅色">
              <SunIcon size={14} />
            </ThemeIcon>
          ),
        },
        {
          value: 'dark',
          ariaLabel: '深色',
          label: (
            <ThemeIcon label="深色">
              <MoonIcon size={14} />
            </ThemeIcon>
          ),
        },
      ]}
      value={theme.mode}
      onChange={(next) => theme.setMode(next as ThemeMode)}
    />
  )
}
