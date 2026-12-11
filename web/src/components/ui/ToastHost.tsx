import { useEffect, useState } from 'react'
import { cn } from '../../lib/format'
import { XIcon } from '../icons'
import { subscribeToast, type ToastItem } from './toast'

const TONE: Record<ToastItem['kind'], string> = {
  success: 'bg-success',
  error: 'bg-danger',
  info: 'bg-info',
}

export function ToastHost() {
  const [items, setItems] = useState<ToastItem[]>([])

  useEffect(() => {
    return subscribeToast((item) => {
      setItems((prev) => [...prev.slice(-3), item])
      window.setTimeout(() => {
        setItems((prev) => prev.filter((entry) => entry.id !== item.id))
      }, 4200)
    })
  }, [])

  return (
    <div
      aria-live="polite"
      aria-atomic="false"
      className="pointer-events-none fixed right-3 bottom-3 z-50 flex w-[min(360px,calc(100vw-1.5rem))] flex-col gap-2"
    >
      {items.map((item) => (
        <div
          key={item.id}
          className="pointer-events-auto flex items-start gap-2 overflow-hidden rounded-lg border border-line bg-surface shadow-lg"
        >
          <span className={cn('h-full min-h-[42px] w-[3px] shrink-0', TONE[item.kind])} />
          <p className="min-w-0 flex-1 py-2.5 text-sm break-words text-ink">{item.message}</p>
          <button
            type="button"
            aria-label="关闭提示"
            className="mt-1.5 mr-1.5 inline-flex size-6 items-center justify-center rounded text-faint hover:bg-hover hover:text-ink"
            onClick={() => setItems((prev) => prev.filter((entry) => entry.id !== item.id))}
          >
            <XIcon size={12} />
          </button>
        </div>
      ))}
    </div>
  )
}
