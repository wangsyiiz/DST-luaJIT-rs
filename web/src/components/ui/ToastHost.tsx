import { useEffect, useState } from 'react'
import { AlertIcon, CheckIcon, TerminalIcon } from '../icons'
import SwipeToast from '../rb/SwipeToast'
import { subscribeToast, type ToastItem } from './toast'

const TONE: Record<ToastItem['kind'], string> = {
  success: 'var(--success)',
  error: 'var(--danger)',
  warn: 'var(--warn)',
  info: 'var(--info)',
}

function ToastIcon({ kind }: { kind: ToastItem['kind'] }) {
  if (kind === 'success') return <CheckIcon size={14} className="text-success-text" />
  if (kind === 'error') return <AlertIcon size={14} className="text-danger-text" />
  if (kind === 'warn') return <AlertIcon size={14} className="text-warn-text" />
  return <TerminalIcon size={14} className="text-info-text" />
}

export function ToastHost() {
  const [items, setItems] = useState<ToastItem[]>([])

  useEffect(() => {
    return subscribeToast((item) => {
      setItems((prev) => [...prev.slice(-3), item])
    })
  }, [])

  return (
    <div className="pointer-events-none fixed right-3 bottom-3 z-50 flex w-[min(380px,calc(100vw-1.5rem))] flex-col gap-2">
      {items.map((item) => (
        <div key={item.id} className="pointer-events-auto min-w-0">
          <SwipeToast
            inline
            title={item.message}
            icon={<ToastIcon kind={item.kind} />}
            onClose={() => setItems((prev) => prev.filter((entry) => entry.id !== item.id))}
            duration={4200}
            slideMs={280}
            width={360}
            radius={12}
            background="var(--surface)"
            color="var(--text)"
            fuseColor={TONE[item.kind]}
            closeButton
            pauseOnHover
            dismissible
            className="rb-toast"
          />
        </div>
      ))}
    </div>
  )
}
