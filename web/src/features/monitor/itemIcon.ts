import type { Item } from '../../lib/api/types'

/** 图标 key → 静态资源 URL 的唯一入口；第二批出 webp 后只改这里。 */
export function iconUrl(item: Pick<Item, 'icon'>): string | null {
  return item.icon ? `/icons/${item.icon}.webp` : null
}

export function itemInitial(item: Pick<Item, 'name_zh' | 'name_en' | 'prefab'>): string {
  const text = item.name_zh || item.name_en || item.prefab
  return text.trim().slice(0, 1).toUpperCase() || '?'
}
