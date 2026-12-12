import { useEffect } from 'react'
import { clearToastKey, toast, toastOnce, type ToastKind } from './toast'

/**
 * 把错误/提示状态转成右下角 toast，渲染为空。
 * 传 onceKey 时同一 key + 消息 30s 内只弹一次；message 变空（恢复）时清掉该 key。
 */
export function ToastOnChange({
  message,
  kind = 'error',
  onceKey,
}: {
  message: string | null | undefined
  kind?: ToastKind
  onceKey?: string
}) {
  useEffect(() => {
    if (!message) {
      if (onceKey) clearToastKey(onceKey)
      return
    }
    if (onceKey) toastOnce(kind, onceKey, message)
    else toast[kind](message)
  }, [message, kind, onceKey])

  return null
}
