import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react'
import { formatLogLine } from './logFormat'

/** 未测量行的初始估算；首次量到单行高度后会收缩到实测值（单行是最小行高）。 */
const ESTIMATED_ROW_HEIGHT = 26
/** 可视区上下各多渲染的行数，避免快速滚动时白屏。 */
const OVERSCAN_ROWS = 8
/** 判定“贴底”的像素容差。 */
const BOTTOM_EPSILON = 2

type Layout = {
  keys: string[]
  offsets: number[]
  heights: number[]
  total: number
}

type Anchor = {
  key: string
  /** 锚点行顶部相对可视区顶部的偏移（负数表示已滚过）。 */
  offsetInViewport: number
  /** 记录时的 scrollTop；用户在此期间滚动过就不再生效。 */
  scrollTop: number
  fallback: { key: string; offsetInViewport: number }[]
}

type PinRequest = {
  force: boolean
  scrollTop: number
}

function buildLayout(keys: string[], measured: Map<string, number>, estimate: number): Layout {
  const offsets = new Array<number>(keys.length)
  const heights = new Array<number>(keys.length)
  let total = 0
  for (let index = 0; index < keys.length; index += 1) {
    const height = measured.get(keys[index]) ?? estimate
    offsets[index] = total
    heights[index] = height
    total += height
  }
  return { keys, offsets, heights, total }
}

/** 第一个 offset > value 的下标（offsets 单调递增）。 */
function upperBound(offsets: number[], value: number): number {
  let low = 0
  let high = offsets.length
  while (low < high) {
    const mid = (low + high) >> 1
    if (offsets[mid] <= value) low = mid + 1
    else high = mid
  }
  return low
}

function firstVisible(layout: Layout, scrollTop: number): number {
  if (layout.keys.length === 0) return 0
  return Math.min(layout.keys.length - 1, Math.max(0, upperBound(layout.offsets, scrollTop) - 1))
}

function makeAnchor(layout: Layout, scrollTop: number): Anchor | null {
  if (layout.keys.length === 0) return null
  const index = firstVisible(layout, scrollTop)
  const fallback: Anchor['fallback'] = []
  for (let next = index + 1; next < Math.min(layout.keys.length, index + 17); next += 1) {
    fallback.push({ key: layout.keys[next], offsetInViewport: layout.offsets[next] - scrollTop })
  }
  return {
    key: layout.keys[index],
    offsetInViewport: layout.offsets[index] - scrollTop,
    scrollTop,
    fallback,
  }
}

/** 让锚点行回到原来的可视位置；锚点已被移出窗口时顺延到后面仍在的行。 */
function anchorTarget(layout: Layout, anchor: Anchor): number | null {
  let index = layout.keys.indexOf(anchor.key)
  let offsetInViewport = anchor.offsetInViewport
  if (index < 0) {
    for (const fallback of anchor.fallback) {
      const found = layout.keys.indexOf(fallback.key)
      if (found >= 0) {
        index = found
        offsetInViewport = fallback.offsetInViewport
        break
      }
    }
  }
  if (index < 0) return null
  return layout.offsets[index] - offsetInViewport
}

/**
 * 按当前字体给 200 行日志算最大内容宽度，保持 `min-w-max` 时代的横向滚动条。
 * 每次 lines 变化只做一次 canvas 测量，与当前渲染了多少行无关。
 */
function measureContentWidth(
  container: HTMLElement,
  lines: string[],
  cache: Map<string, number>,
): number {
  const style = window.getComputedStyle(container)
  const canvas = document.createElement('canvas')
  const context = canvas.getContext('2d')
  if (!context) return 0
  context.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`
  // 结构化行：px-2.5 两侧 20 + 行号 36 + gap-2 × 4 + 时间戳 132 + 级别 48 + 来源 120。
  const FORMATTED_FIXED = 388
  // 非结构化行：px-2.5 两侧 20 + 行号 36 + gap-2。
  const RAW_FIXED = 64
  let widest = 0
  for (const line of lines) {
    const cached = cache.get(line)
    if (cached !== undefined) {
      if (cached > widest) widest = cached
      continue
    }
    const parsed = formatLogLine(line)
    const text = parsed.parsed ? parsed.message : parsed.raw
    let textWidth = 0
    for (const part of text.split('\n')) {
      const width = context.measureText(part).width
      if (width > textWidth) textWidth = width
    }
    const total = Math.ceil((parsed.parsed ? FORMATTED_FIXED : RAW_FIXED) + textWidth + 4)
    cache.set(line, total)
    if (total > widest) widest = total
  }
  return widest
}

export type VirtualLogRows = {
  /** 当前应渲染的行下标区间 [start, end)。 */
  start: number
  end: number
  /** 每行的 top 偏移（绝对定位用）。 */
  offsets: number[]
  /** spacer 总高度。 */
  totalHeight: number
  /** 内层宽度：至少铺满容器，长行时等于内容最大宽度以保留横向滚动。 */
  contentWidth: number
  contentRef: RefObject<HTMLDivElement | null>
}

/**
 * 小型可变高度虚拟列表：只渲染可视区 + overscan 的行。
 * - ResizeObserver 量已渲染行，未量的行用估算高度；
 * - 测量导致上方高度变化时，用“首个可视行”锚点修正 scrollTop；
 * - follow 开启时贴底；关闭时按锚点保持可视内容不跳。
 */
export function useVirtualLogRows({
  keys,
  lines,
  follow,
  scrollRef,
}: {
  keys: string[]
  lines: string[]
  follow: boolean
  scrollRef: RefObject<HTMLDivElement | null>
}): VirtualLogRows {
  const contentRef = useRef<HTMLDivElement | null>(null)
  const [measured, setMeasured] = useState<Map<string, number>>(() => new Map())
  const measuredRef = useRef<Map<string, number>>(new Map())
  const [estimate, setEstimate] = useState(ESTIMATED_ROW_HEIGHT)
  const widthCacheRef = useRef<Map<string, number>>(new Map())
  const [viewport, setViewport] = useState({ width: 0, height: 0 })
  const [scrollTop, setScrollTop] = useState(0)
  const [contentWidth, setContentWidth] = useState(0)

  const scrollTopRef = useRef(0)
  const stickRef = useRef(true)
  const layoutRef = useRef<Layout>({ keys: [], offsets: [], heights: [], total: 0 })
  const prevKeysRef = useRef(keys)
  const prevFollowRef = useRef(follow)
  const pendingAnchorRef = useRef<Anchor | null>(null)
  const pinBottomRef = useRef<PinRequest | null>(null)
  const widthRef = useRef(0)
  const observedRowsRef = useRef(new Set<Element>())
  const rowObserverRef = useRef<ResizeObserver | null>(null)

  const layout = useMemo(() => buildLayout(keys, measured, estimate), [keys, measured, estimate])

  const visible = useMemo(() => {
    const count = layout.keys.length
    if (count === 0 || viewport.height <= 0) return { start: 0, end: 0 }
    const top = Math.max(0, scrollTop)
    const first = Math.min(count - 1, Math.max(0, upperBound(layout.offsets, top) - 1))
    const last = Math.min(count, upperBound(layout.offsets, top + viewport.height) + 1)
    return {
      start: Math.max(0, first - OVERSCAN_ROWS),
      end: Math.min(count, last + OVERSCAN_ROWS),
    }
  }, [layout, scrollTop, viewport.height])

  // 行高测量：所有已渲染的 [data-log-key] 节点共用一个 ResizeObserver。
  useLayoutEffect(() => {
    const observer = new ResizeObserver((entries) => {
      const element = scrollRef.current
      if (!element) return
      if (stickRef.current) {
        pinBottomRef.current = { force: false, scrollTop: element.scrollTop }
      } else {
        // 只有“锚点上方”的行被量到才需要补偿；视口内/下方的高度变化不影响锚点。
        const anchorIndex = firstVisible(layoutRef.current, element.scrollTop)
        let above = false
        for (const entry of entries) {
          const key = (entry.target as HTMLElement).dataset.logKey
          if (!key) continue
          const index = layoutRef.current.keys.indexOf(key)
          if (index >= 0 && index < anchorIndex) {
            above = true
            break
          }
        }
        if (above) pendingAnchorRef.current = makeAnchor(layoutRef.current, element.scrollTop)
      }
      const heights = measuredRef.current
      let changed = false
      let smallest = Number.POSITIVE_INFINITY
      for (const entry of entries) {
        const node = entry.target as HTMLElement
        const key = node.dataset.logKey
        if (!key) continue
        const block = entry.borderBoxSize?.[0]?.blockSize ?? node.offsetHeight
        if (!Number.isFinite(block) || block <= 0) continue
        if (block < smallest) smallest = block
        const previous = heights.get(key)
        if (previous === undefined || Math.abs(previous - block) > 0.1) {
          heights.set(key, block)
          changed = true
        }
      }
      if (changed) setMeasured(new Map(heights))
      if (smallest < Number.POSITIVE_INFINITY) {
        setEstimate((previous) => (smallest + 0.05 < previous ? smallest : previous))
      }
    })
    rowObserverRef.current = observer
    const observed = observedRowsRef.current
    const root = contentRef.current
    root?.querySelectorAll('[data-log-key]').forEach((node) => {
      observed.add(node)
      observer.observe(node)
    })
    return () => {
      observer.disconnect()
      observed.clear()
    }
  }, [scrollRef])

  // 每次 commit 后同步观察集合（只 observe 新挂上的行，unobserve 离开的行）。
  useLayoutEffect(() => {
    const observer = rowObserverRef.current
    const root = contentRef.current
    if (!observer || !root) return
    const current = new Set<Element>()
    root.querySelectorAll('[data-log-key]').forEach((node) => {
      current.add(node)
      if (!observedRowsRef.current.has(node)) {
        observedRowsRef.current.add(node)
        observer.observe(node)
      }
    })
    for (const node of observedRowsRef.current) {
      if (!current.has(node)) {
        observedRowsRef.current.delete(node)
        observer.unobserve(node)
      }
    }
  })

  // 滚动与容器尺寸：尺寸变化时清空测量值（列宽变了，换行与行高都会变）。
  useEffect(() => {
    const element = scrollRef.current
    if (!element) return
    const onScroll = () => {
      scrollTopRef.current = element.scrollTop
      stickRef.current =
        element.scrollHeight - element.scrollTop - element.clientHeight <= BOTTOM_EPSILON
      setScrollTop(element.scrollTop)
    }
    const observer = new ResizeObserver(() => {
      const width = element.clientWidth
      const height = element.clientHeight
      if (width !== widthRef.current) {
        widthRef.current = width
        measuredRef.current = new Map()
        setMeasured(measuredRef.current)
      }
      setViewport((previous) =>
        previous.width === width && previous.height === height ? previous : { width, height },
      )
      stickRef.current =
        element.scrollHeight - element.scrollTop - element.clientHeight <= BOTTOM_EPSILON
    })
    observer.observe(element)
    onScroll()
    element.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      element.removeEventListener('scroll', onScroll)
      observer.disconnect()
    }
  }, [scrollRef])

  // 内容最大宽度：一次性 canvas 测量，随 lines / 容器宽度变化重算。
  useEffect(() => {
    const element = scrollRef.current
    if (!element || lines.length === 0) {
      setContentWidth(0)
      return
    }
    const width = measureContentWidth(element, lines, widthCacheRef.current)
    setContentWidth((previous) => (previous === width ? previous : width))
  }, [lines, viewport.width, scrollRef])

  // 每次 commit 后消化“贴底 / 锚点”请求：绘制前修正 scrollTop，避免测量跳动。
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- 无依赖数组：每次 commit 都要按最新布局修正
  useLayoutEffect(() => {
    const element = scrollRef.current
    if (!element) return
    if (prevKeysRef.current !== keys) {
      if (follow && stickRef.current)
        pinBottomRef.current = { force: true, scrollTop: scrollTopRef.current }
      else pendingAnchorRef.current = makeAnchor(layoutRef.current, scrollTopRef.current)
      prevKeysRef.current = keys
    }
    if (follow && !prevFollowRef.current && stickRef.current) {
      pinBottomRef.current = { force: true, scrollTop: element.scrollTop }
    }
    prevFollowRef.current = follow

    let adjusted = false
    if (pendingAnchorRef.current) {
      const anchor = pendingAnchorRef.current
      pendingAnchorRef.current = null
      const target =
        Math.abs(element.scrollTop - anchor.scrollTop) <= 1
          ? anchorTarget(layout, anchor)
          : null
      if (target !== null) {
        const max = Math.max(0, element.scrollHeight - element.clientHeight)
        element.scrollTop = Math.min(max, Math.max(0, target))
        scrollTopRef.current = element.scrollTop
        adjusted = true
      }
    } else if (pinBottomRef.current) {
      const pin = pinBottomRef.current
      pinBottomRef.current = null
      if (pin.force || Math.abs(element.scrollTop - pin.scrollTop) <= 1) {
        element.scrollTop = element.scrollHeight
        scrollTopRef.current = element.scrollTop
        adjusted = true
      }
    }
    if (adjusted || !follow) {
      stickRef.current =
        element.scrollHeight - element.scrollTop - element.clientHeight <= BOTTOM_EPSILON
    }
    layoutRef.current = layout
  })

  return {
    start: visible.start,
    end: visible.end,
    offsets: layout.offsets,
    totalHeight: layout.total,
    contentWidth,
    contentRef,
  }
}
