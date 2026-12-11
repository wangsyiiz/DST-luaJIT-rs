import { lazy, Suspense, useEffect, useState } from 'react'
import { useEffects } from '../../app/effects'
import { useIsDark } from '../../app/useIsDark'
import { resolveCssColor, toHex } from '../../lib/cssColor'
import { useMediaQuery } from '../../lib/useMediaQuery'

/** 懒加载，SplashCursor 单独成一个 chunk，不进首屏主 bundle。 */
const SplashCursor = lazy(() => import('../rb/SplashCursor/SplashCursor'))

/**
 * 全局鼠标流体背景（React Bits SplashCursor）。
 *
 * 层级：fixed inset-0，z-index 0，位于画布底色之上、所有内容层之下（内容层是 z-10）。
 * 不透明度 ~0.3（深色略降），pointer-events 全部交给 canvas 的 pointer-events-none。
 * 降级：动效开关关闭 / prefers-reduced-motion / 触屏（非 pointer: fine）/ 页面隐藏 时都不渲染。
 */
export function CursorBackdrop() {
  const { motionEnabled } = useEffects()
  const finePointer = useMediaQuery('(pointer: fine)')
  const dark = useIsDark()
  const [hidden, setHidden] = useState(
    () => typeof document !== 'undefined' && document.visibilityState === 'hidden',
  )

  useEffect(() => {
    const onVisibility = () => setHidden(document.visibilityState === 'hidden')
    document.addEventListener('visibilitychange', onVisibility)
    return () => document.removeEventListener('visibilitychange', onVisibility)
  }, [])

  if (!motionEnabled || !finePointer || hidden) return null

  const colors = [
    toHex(resolveCssColor('var(--accent)', '#dedede')),
    toHex(resolveCssColor('var(--info)', '#a371f7')),
    toHex(resolveCssColor('var(--success)', '#3bb950')),
  ]

  return (
    <Suspense fallback={null}>
      <SplashCursor
        zIndex={0}
        quality="medium"
        colors={colors}
        rainbow={false}
        intensity={0.8}
        size={0.9}
        force={0.9}
        glow={0}
        clickSplash
        theme={dark ? 'dark' : 'light'}
        className="pointer-events-none"
        style={{ opacity: dark ? 0.22 : 0.3 }}
      />
    </Suspense>
  )
}
