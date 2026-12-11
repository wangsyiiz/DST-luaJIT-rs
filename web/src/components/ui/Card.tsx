import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from 'react'
import { useEffects } from '../../app/effects'
import { cn } from '../../lib/format'

/**
 * 面板光效：读取指针在面板内的位置，写进 CSS 变量。
 * 每帧最多写一次，避免 pointermove 触发 React 重渲染。
 */
function usePanelGlow(ref: RefObject<HTMLElement | null>, enabled: boolean) {
  useEffect(() => {
    const element = ref.current
    if (!enabled || !element) return undefined
    let frame = 0
    let x = -9999
    let y = -9999
    const apply = () => {
      frame = 0
      element.style.setProperty('--panel-x', `${x}px`)
      element.style.setProperty('--panel-y', `${y}px`)
    }
    const onMove = (event: PointerEvent) => {
      const rect = element.getBoundingClientRect()
      if (!rect.width || !rect.height) return
      x = event.clientX - rect.left
      y = event.clientY - rect.top
      if (!frame) frame = requestAnimationFrame(apply)
    }
    const onEnter = () => element.style.setProperty('--panel-glow', '1')
    const onLeave = () => element.style.setProperty('--panel-glow', '0')
    element.addEventListener('pointermove', onMove, { passive: true })
    element.addEventListener('pointerenter', onEnter)
    element.addEventListener('pointerleave', onLeave)
    return () => {
      if (frame) cancelAnimationFrame(frame)
      element.removeEventListener('pointermove', onMove)
      element.removeEventListener('pointerenter', onEnter)
      element.removeEventListener('pointerleave', onLeave)
      element.style.removeProperty('--panel-glow')
    }
  }, [ref, enabled])
}

export function Card({
  className,
  children,
  as: Tag = 'section',
  glow = true,
  enterIndex = 0,
}: {
  className?: string
  children: ReactNode
  as?: 'section' | 'div' | 'article'
  glow?: boolean
  /** 同屏进场错峰序号（每个 30ms），只在首次挂载时生效。 */
  enterIndex?: number
}) {
  const effects = useEffects()
  // 冻结挂载时的动效开关：数据刷新不重放，之后开关变化也不会补播。
  const [animate] = useState(effects.motionEnabled)
  const glowActive = glow && effects.motionEnabled
  const ref = useRef<HTMLDivElement | null>(null)
  usePanelGlow(ref, glowActive)
  const Component = Tag as 'div'

  return (
    <Component
      ref={ref}
      className={cn(
        'relative isolate rounded-xl border border-line bg-transparent',
        animate && 'panel-enter',
        className,
      )}
      style={
        (animate
          ? { '--panel-enter-delay': `${Math.min(enterIndex, 8) * 30}ms` }
          : undefined) as CSSProperties | undefined
      }
    >
      {glowActive ? (
        <>
          <span aria-hidden="true" className="panel-glow-inner" />
          <span aria-hidden="true" className="panel-glow-border" />
        </>
      ) : null}
      {children}
    </Component>
  )
}

export function CardHeader({
  title,
  subtitle,
  aside,
  className,
}: {
  title: ReactNode
  subtitle?: ReactNode
  aside?: ReactNode
  className?: string
}) {
  return (
    <header
      className={cn(
        'flex min-h-11 items-center justify-between gap-3 border-b border-line px-3.5 py-2',
        className,
      )}
    >
      <div className="min-w-0">
        <h2 className="truncate text-md font-semibold tracking-tight text-ink">{title}</h2>
        {subtitle === undefined ? null : (
          <p className="mt-0.5 truncate text-xs text-faint">{subtitle}</p>
        )}
      </div>
      {aside === undefined ? null : <div className="flex shrink-0 items-center gap-2">{aside}</div>}
    </header>
  )
}
