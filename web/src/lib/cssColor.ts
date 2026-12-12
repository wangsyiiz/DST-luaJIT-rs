/**
 * 设计 token → 具体颜色的解析工具。
 *
 * vendor 进来的 canvas/WebGL 组件（StarBorder、SplashCursor）只接受具体颜色值，
 * 不能直接吃 `var(--x)`，这里用隐藏探针元素让浏览器把 token（含 light-dark()）
 * 解析成 computed color，再按需要转 hex / rgb。
 */

export function resolveCssColor(token: string, fallback = '#000000'): string {
  if (typeof document === 'undefined') return fallback
  const probe = document.createElement('span')
  probe.style.display = 'none'
  probe.style.color = token
  document.body.appendChild(probe)
  const value = getComputedStyle(probe).color
  probe.remove()
  return value || fallback
}

export function toHex(color: string): string {
  if (color.startsWith('#')) return color
  const match = color.match(/rgba?\(([^)]+)\)/)
  if (!match) return '#000000'
  const [r = 0, g = 0, b = 0] = match[1].split(/[\s,/]+/).map(Number)
  const hex = (value: number) => Math.max(0, Math.min(255, Math.round(value))).toString(16).padStart(2, '0')
  return `#${hex(r)}${hex(g)}${hex(b)}`
}
