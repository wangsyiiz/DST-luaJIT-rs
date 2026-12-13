import { useEffect, useId, useRef, type ReactNode, type SyntheticEvent } from 'react'
import { XIcon } from '../icons'
import { cn } from '../../lib/format'
import { IconButton } from './Button'

export function Dialog({
  open,
  onClose,
  title,
  description,
  toolbar,
  children,
  footer,
  size = 'default',
}: {
  open: boolean
  onClose: () => void
  title: string
  description?: string
  toolbar?: ReactNode
  children?: ReactNode
  footer?: ReactNode
  size?: 'default' | 'wide'
}) {
  const ref = useRef<HTMLDialogElement | null>(null)
  const titleId = useId()

  useEffect(() => {
    const dialog = ref.current
    if (!dialog) return
    if (open) {
      if (!dialog.open) dialog.showModal()
      return
    }
    if (dialog.open) dialog.close()
  }, [open])

  function handleCancel(event: SyntheticEvent<HTMLDialogElement>) {
    event.preventDefault()
  }

  return (
    <dialog
      ref={ref}
      aria-labelledby={titleId}
      className="fixed inset-0 m-0 h-full max-h-none w-full max-w-none bg-transparent p-0"
      onCancel={handleCancel}
    >
      <div className="flex min-h-full items-center justify-center p-3 sm:p-6">
        <div
          className={cn(
            'mx-auto flex max-h-[85vh] w-fit flex-col overflow-hidden rounded-xl border border-line bg-surface text-ink shadow-2xl max-[899px]:max-w-[calc(100vw-2rem)]',
            size === 'wide'
              ? 'min-w-[min(46rem,80vw,calc(100vw-2rem))] max-w-[min(80vw,1200px)]'
              : 'min-w-[min(320px,calc(100vw-2rem))] max-w-[50vw]',
          )}
        >
          <header className="flex items-start justify-between gap-3 border-b border-line px-4 py-3">
            <div className="min-w-0">
              <h2 id={titleId} className="text-md font-semibold break-words">
                {title}
              </h2>
              {description ? (
                <p className="mt-1 text-sm break-words text-muted">{description}</p>
              ) : null}
            </div>
            <IconButton label="关闭" onClick={onClose}>
              <XIcon size={14} />
            </IconButton>
          </header>
          {toolbar === undefined ? null : (
            <div className="shrink-0 border-b border-line px-4 py-2">{toolbar}</div>
          )}
          {children === undefined ? null : (
            <div className="scroll-slim min-h-0 flex-1 overflow-y-auto px-4 py-3.5">
              {children}
            </div>
          )}
          {footer === undefined ? null : (
            <footer className="flex items-center justify-end gap-2 border-t border-line px-4 py-3">
              {footer}
            </footer>
          )}
        </div>
      </div>
    </dialog>
  )
}
