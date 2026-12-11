import { useTheme, type ThemeMode } from '../../app/theme-context'
import { SegmentedTabs } from './SegmentedTabs'

/** 顶栏三选一互斥按钮组；复用 RubberSegment，不写死第二套 switch。 */
export function ThemeSwitch() {
  const theme = useTheme()
  return (
    <SegmentedTabs
      ariaLabel="主题"
      items={[
        { value: 'system', label: '系统' },
        { value: 'light', label: '浅色' },
        { value: 'dark', label: '深色' },
      ]}
      value={theme.mode}
      onChange={(next) => theme.setMode(next as ThemeMode)}
    />
  )
}
