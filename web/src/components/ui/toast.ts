export type ToastKind = 'success' | 'error' | 'info' | 'warn'

export type ToastItem = {
  id: number
  kind: ToastKind
  message: string
}

type Listener = (item: ToastItem) => void

const listeners = new Set<Listener>()
let nextId = 1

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
