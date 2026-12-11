import {
  useEffect,
  useId,
  useState,
  type ComponentType,
  type CSSProperties,
  type ReactNode,
} from 'react'
import { animate } from 'motion/react'
import { useEffects } from '../../app/effects'
import { useIsDark } from '../../app/useIsDark'
import { cn } from '../../lib/format'
import SpotlightCard, { type SpotlightCardProps } from '../rb/SpotlightCard/SpotlightCard'

/**
 * SpotlightCard 的根 div 没有对外暴露 ref（内部 ref 会被外部传入的 ref 覆盖），
 * 进场动画用 useId 定位根节点，避免改动 registry 源码。
 */
const SpotlightPanel = SpotlightCard as ComponentType<SpotlightCardProps>

export function Card({
  className,
  children,
  glow = true,
  enterIndex = 0,
  padded = false,
  radius,
}: {
  className?: string
  children: ReactNode
  glow?: boolean
  /** 同屏进场错峰序号（每个 30ms），只在首次挂载时生效。 */
  enterIndex?: number
  /** 面板自身需要内边距时置 true，并在 className 里给 !px-* / !py-*。 */
  padded?: boolean
  /** 需要非 12px 圆角时用（例如沿用原 rounded-lg 的 8px）。 */
  radius?: number
}) {
  const effects = useEffects()
  const dark = useIsDark()
  // 冻结挂载时的动效开关：数据刷新不重放，之后开关变化也不会补播。
  const [animateIn] = useState(effects.motionEnabled)
  const useSpotlight = glow && effects.motionEnabled
  const id = useId()

  // 进场补间由 motion 驱动（不是手写 keyframes）：200ms、上移 8px、淡入、30ms 错峰。
  useEffect(() => {
    const element = document.getElementById(id)
    if (!animateIn || !element) return undefined
    const controls = animate(
      element,
      { opacity: 1, y: 0 },
      {
        duration: 0.2,
        delay: Math.min(enterIndex, 8) * 0.03,
        ease: [0.22, 0.61, 0.36, 1],
      },
    )
    return () => controls.stop()
  }, [animateIn, enterIndex, id])

  const shared = {
    id,
    'data-panel': '1',
    className: cn(
      'relative isolate overflow-hidden rounded-xl border border-line',
      padded ? null : '!p-0',
      className,
    ),
    style: {
      ...(radius !== undefined ? { borderRadius: radius } : null),
      ...(animateIn ? { opacity: 0, transform: 'translateY(8px)' } : null),
    } as CSSProperties,
  }

  // 动效关闭或 MagicBento opt-out 时不挂 SpotlightCard（连光效层一起不渲染）。
  if (!useSpotlight) {
    return <div {...shared}>{children}</div>
  }

  return (
    <SpotlightPanel
      {...shared}
      theme={dark ? 'dark' : 'light'}
      spotlightColor="var(--accent)"
      spotlightSize={260}
      softness={0.7}
      intensity={0.08}
      borderGlow={0.42}
      proximity={0}
      smoothing={0.3}
      flare={false}
      grain={0}
      ambient={false}
      className={cn(radius === undefined ? '!rounded-xl' : null, shared.className)}
      style={{
        '--spotlight-card-surface': 'transparent',
        '--spotlight-card-shadow': 'none',
        '--spotlight-card-border': 'transparent',
        ...shared.style,
      } as CSSProperties}
    >
      {children}
    </SpotlightPanel>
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
