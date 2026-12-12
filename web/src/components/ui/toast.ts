export type ToastKind = 'success' | 'error' | 'info' | 'warn'

export type ToastItem = {
  id: number
  kind: ToastKind
  message: string
}

type Listener = (item: ToastItem) => void

const listeners = new Set<Listener>()
let nextId = 1
const DEDUPE_MS = 30_000
const recent = new Map<string, { message: string; at: number }>()

function emit(kind: ToastKind, message: string) {
  const item: ToastItem = { id: nextId++, kind, message }
  for (const listener of listeners) listener(item)
}

export function subscribeToast(listener: Listener): () => void {
  listeners.add(listener)
  return () => listeners.delete(listener)
}

export const toast = {
  success(message: string) {
    emit('success', message)
  },
  error(message: string) {
    emit('error', message)
  },
  warn(message: string) {
    emit('warn', message)
  },
  info(message: string) {
    emit('info', message)
  },
}

/**
 * 轮询接口的同一错误在 30s 内只弹一次；不同消息各弹一次。
 * 调用方在错误恢复后 clearToastKey，下一次再错会重新弹。
 */
export function toastOnce(kind: ToastKind, key: string, message: string, ttlMs = DEDUPE_MS) {
  const now = Date.now()
  const last = recent.get(key)
  if (last && last.message === message && now - last.at < ttlMs) return
  recent.set(key, { message, at: now })
  emit(kind, message)
}

export function clearToastKey(key: string) {
  recent.delete(key)
}
