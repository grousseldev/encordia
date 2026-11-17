// The web app's one modal shell: an overlay with a centred `role="dialog"`
// box, titled (`aria-labelledby` points at the title), holding free content.
// Escape and a click on the overlay call `onClose`. When it opens, the focus
// goes to the element marked `data-dialog-safe` (else the first focusable
// one), Tab and Shift+Tab loop inside, and when it closes the focus goes
// back to the element that had it. No dependency: `ConfirmDialog` and
// `RunWorkflowDialog` are built on it.

import { useEffect, useId, useRef, type ReactNode } from 'react'

/** Put this attribute on the element that should get the focus when the
 * dialog opens (the harmless button of a confirmation). */
export const DIALOG_SAFE_ATTRIBUTE = 'data-dialog-safe'

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'

export interface DialogProps {
  title: string
  /** Escape and a click outside call it; the caller decides whether to close. */
  onClose: () => void
  /** Tailwind width class of the box. */
  widthClass?: string
  children: ReactNode
}

export function Dialog({ title, onClose, widthClass = 'max-w-md', children }: DialogProps) {
  const titleId = useId()
  const box = useRef<HTMLDivElement>(null)
  // The latest `onClose`, read by the listener, so a new callback on each
  // render neither re-registers it nor moves the focus again.
  const close = useRef(onClose)
  useEffect(() => {
    close.current = onClose
  })
  useEffect(() => {
    const dialog = box.current
    if (dialog === null) return
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null
    const first =
      dialog.querySelector<HTMLElement>(`[${DIALOG_SAFE_ATTRIBUTE}]`) ??
      dialog.querySelector<HTMLElement>(FOCUSABLE)
    first?.focus()

    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        close.current()
        return
      }
      if (event.key !== 'Tab' || dialog === null) return
      const items = Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE))
      if (items.length === 0) {
        event.preventDefault()
        return
      }
      const firstItem = items[0]
      const lastItem = items[items.length - 1]
      const active = document.activeElement
      if (!dialog.contains(active)) {
        event.preventDefault()
        firstItem.focus()
      } else if (event.shiftKey && active === firstItem) {
        event.preventDefault()
        lastItem.focus()
      } else if (!event.shiftKey && active === lastItem) {
        event.preventDefault()
        firstItem.focus()
      }
    }
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      opener?.focus()
    }
  }, [])

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-canvas/80 backdrop-blur-sm pt-24"
      onClick={(event) => {
        if (event.target === event.currentTarget) close.current()
      }}
    >
      <div
        ref={box}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        className={`w-full ${widthClass} rounded-lg border border-border bg-surface-2 shadow-lg`}
      >
        <h2 id={titleId} className="px-4 pt-3 text-lg font-semibold">
          {title}
        </h2>
        {children}
      </div>
    </div>
  )
}
