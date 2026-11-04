// A command the user pastes in their own terminal (milestone 6m, ADR 0040,
// spec #371): an icon button that opens a popover just below it, with the
// command on one line. It knows nothing about `cd` or Workflows: the caller
// passes the text and the button's accessible name. The popover is a
// non-modal `role="dialog"` (no focus trap, the focus stays on the button),
// hand-made: no library, no `popover` attribute, no `Dialog` shell.

import { useEffect, useId, useRef, useState } from 'react'

export interface CopyCommandProps {
  /** The text to show. */
  command: string
  /** The accessible name of the button, and of the popover. */
  label: string
}

export function CopyCommand({ command, label }: CopyCommandProps) {
  const popoverId = useId()
  const [open, setOpen] = useState(false)
  const wrapper = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  // The document listeners exist only while the popover is open.
  useEffect(() => {
    if (!open) return
    function onKeyDown(event: KeyboardEvent) {
      if (event.key !== 'Escape') return
      setOpen(false)
      button.current?.focus()
    }
    function onPointerDown(event: PointerEvent) {
      if (event.target instanceof Node && wrapper.current?.contains(event.target)) return
      setOpen(false)
    }
    document.addEventListener('keydown', onKeyDown)
    document.addEventListener('pointerdown', onPointerDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      document.removeEventListener('pointerdown', onPointerDown)
    }
  }, [open])
  return (
    <span ref={wrapper} className="relative inline-block align-middle">
      <button
        ref={button}
        type="button"
        aria-label={label}
        aria-expanded={open}
        aria-controls={popoverId}
        onClick={() => setOpen((wasOpen) => !wasOpen)}
        className="rounded p-0.5 text-neutral-500 hover:bg-neutral-100 hover:text-neutral-900"
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
          <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
          <path d="M10.5 3.5v-.5a1.5 1.5 0 0 0-1.5-1.5H3A1.5 1.5 0 0 0 1.5 3v6A1.5 1.5 0 0 0 3 10.5h.5" />
        </svg>
      </button>
      {open && (
        <div
          id={popoverId}
          role="dialog"
          aria-label={label}
          className="absolute left-0 top-full z-20 mt-1 w-max max-w-[min(32rem,90vw)] rounded border border-neutral-300 bg-white p-2 shadow-md"
        >
          <div title={command} className="overflow-hidden text-ellipsis whitespace-pre font-mono text-xs text-neutral-900">
            {command}
          </div>
        </div>
      )}
    </span>
  )
}
