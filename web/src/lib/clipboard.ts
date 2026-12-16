/**
 * 写入剪贴板：优先使用 Clipboard API；非安全上下文（如 HTTP 局域网 IP）
 * 下 `navigator.clipboard` 不可用或被拒时回退到 textarea + execCommand。
 */
export async function writeClipboard(text: string): Promise<void> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text)
      return
    } catch {
      // 非安全上下文或权限被拒时退回 execCommand。
    }
  }
  const area = document.createElement('textarea')
  area.value = text
  area.setAttribute('readonly', '')
  area.style.position = 'fixed'
  area.style.top = '-1000px'
  document.body.appendChild(area)
  area.select()
  try {
    if (!document.execCommand('copy')) throw new Error('浏览器拒绝复制')
  } finally {
    document.body.removeChild(area)
  }
}
