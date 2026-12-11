const DOW = ['周日', '周一', '周二', '周三', '周四', '周五', '周六']

function hourMinute(hour: string, minute: string): string | null {
  const h = Number(hour)
  const m = Number(minute)
  if (!Number.isInteger(h) || !Number.isInteger(m) || h < 0 || h > 23 || m < 0 || m > 59) return null
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`
}

/** 只给人话提示；真正是否合法仍以后端 preview 为准。 */
export function describeCron(cron: string): string {
  const fields = cron.trim().split(/\s+/)
  if (fields.length !== 5 && fields.length !== 6) return '自定义 cron'
  const [second, minute, hour, dom, month, dow] =
    fields.length === 6 ? fields : ['0', ...fields]
  void month

  if (fields.length === 6) {
    if (cron.trim() === '* * * * * *') return '每秒'
    if (second.startsWith('*/') && minute === '*' && hour === '*') {
      return `每 ${second.slice(2)} 秒`
    }
  }
  if (minute === '*' && hour === '*' && second === '0') return '每分钟'
  if (minute.startsWith('*/') && hour === '*') return `每 ${minute.slice(2)} 分钟`
  if (minute === '*' && hour === '*' && second !== '0') return '每分钟'
  if (hour === '*' && /^\d+$/.test(minute)) return `每小时第 ${minute} 分`

  const hm = hourMinute(hour, minute)
  if (!hm) return '自定义 cron'
  const time = second !== '0' ? `${hm}:${String(Number(second)).padStart(2, '0')}` : hm
  if (dom === '*' && dow === '*') return `每天 ${time}`
  if (dom !== '*' && dow === '*') return `每月 ${dom} 日 ${time}`
  if (dom === '*' && /^\d$/.test(dow)) return `每${DOW[Number(dow)] ?? dow} ${time}`
  if (dom === '*' && dow === '1-5') return `工作日 ${time}`
  return `自定义 cron · ${time}`
}

export function isFiveOrSixFields(cron: string): boolean {
  const fields = cron.trim().split(/\s+/).filter(Boolean)
  return fields.length === 5 || fields.length === 6
}
