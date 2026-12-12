/** 纯格式化函数，不依赖 React。 */

export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter((part): part is string => typeof part === 'string' && part !== '').join(' ')
}

export function formatDuration(totalSeconds: number): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds <= 0) return '0s'
  const seconds = Math.floor(totalSeconds)
  const days = Math.floor(seconds / 86400)
  const hours = Math.floor((seconds % 86400) / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const rest = seconds % 60
  if (days > 0) return `${days}d ${hours}h`
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, '0')}m`
  if (minutes > 0) return `${minutes}m ${String(rest).padStart(2, '0')}s`
  return `${rest}s`
}

export function formatUptime(totalSeconds: number): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds <= 0) return '00:00:00'
  const seconds = Math.floor(totalSeconds)
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const rest = seconds % 60
  return `${String(hours).padStart(2, '0')}:${String(minutes).padStart(2, '0')}:${String(rest).padStart(2, '0')}`
}

export function formatUnixTime(unixSeconds: number | null | undefined): string {
  if (!unixSeconds) return '—'
  const date = new Date(unixSeconds * 1000)
  if (Number.isNaN(date.getTime())) return '—'
  return new Intl.DateTimeFormat('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
  }).format(date)
}

export function formatTimeAgo(unixSeconds: number | null | undefined): string {
  if (!unixSeconds) return '—'
  const delta = Math.max(0, Math.floor(Date.now() / 1000) - unixSeconds)
  if (delta < 5) return '刚刚'
  if (delta < 60) return `${delta} 秒前`
  if (delta < 3600) return `${Math.floor(delta / 60)} 分钟前`
  if (delta < 86400) return `${Math.floor(delta / 3600)} 小时前`
  return `${Math.floor(delta / 86400)} 天前`
}

export function formatRelativeFuture(unixSeconds: number | null | undefined): string {
  if (!unixSeconds) return '—'
  const delta = Math.floor(unixSeconds - Date.now() / 1000)
  if (delta <= 0) return '即将执行'
  if (delta < 60) return `${delta} 秒后`
  if (delta < 3600) return `${Math.floor(delta / 60)} 分钟后`
  if (delta < 86400) return `${Math.floor(delta / 3600)} 小时后`
  return `${Math.floor(delta / 86400)} 天后`
}

export function formatKB(kb: number): string {
  if (!Number.isFinite(kb) || kb <= 0) return '0 KB'
  if (kb >= 1024 * 1024) return `${(kb / 1024 / 1024).toFixed(2)} GB`
  if (kb >= 1024) return `${(kb / 1024).toFixed(1)} MB`
  return `${Math.round(kb)} KB`
}

export function formatMB(mb: number): string {
  if (!Number.isFinite(mb) || mb <= 0) return '0 MB'
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`
  return `${mb.toFixed(mb < 10 ? 2 : 1)} MB`
}

export function formatNumber(value: number, digits = 0): string {
  if (!Number.isFinite(value)) return '—'
  return value.toFixed(digits)
}

export function shortId(value: string, length = 8): string {
  return value.length <= length ? value : value.slice(0, length)
}

export function formatValue(value: unknown): string {
  if (value === null || value === undefined) return '—'
  if (typeof value === 'boolean') return value ? '开' : '关'
  if (typeof value === 'number') return String(value)
  if (typeof value === 'string') return value === '' ? '（空）' : value
  return JSON.stringify(value)
}
