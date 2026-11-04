// A command the user pastes in their own terminal (milestone 6m, ADR 0040,
// spec #371): an icon button that opens a popover just below it, with the
// command on one line and a Copy button. It knows nothing about `cd` or
// Workflows: the caller passes the text and the button's accessible name. The
// popover is a non-modal `role="dialog"` (no focus trap, the focus stays on
// the button), hand-made: no library, no `popover` attribute, no `Dialog`
// shell. No `document.execCommand('copy')` fallback: when the browser refuses,
// the command stays selectable.

import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react'

const COPIED_MS = 2000
// The gap kept between the popover and the right edge of the window.
const EDGE_PX = 8

export interface CopyCommandProps {
  /** The text to show and to copy. */
  command: string
  /** The accessible name of the button, and of the popover. */
  label: string
}

type CopyState = 'idle' | 'copied' | 'failed'

export function CopyCommand({ command, label }: CopyCommandProps) {
  const popoverId = useId()
  const [open, setOpen] = useState(false)
  const [copyState, setCopyState] = useState<CopyState>('idle')
  const [room, setRoom] = useState<number | undefined>(undefined)
  const wrapper = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  // Bumped on every attempt and on close, so a write that settles late is dropped.
  const attempt = useRef(0)
  const dropPendingCopy = useCallback(() => {
    attempt.current += 1
    clearTimeout(timer.current)
  }, [])
  const close = useCallback(() => {
    dropPendingCopy()
    setCopyState('idle')
    setOpen(false)
  }, [dropPendingCopy])
  useEffect(() => dropPendingCopy, [dropPendingCopy])
  // The popover is left-aligned on the button, which may sit far right in the
  // header: its width is capped at the room left before the window's edge.
  useLayoutEffect(() => {
    if (!open || !button.current) return
    const left = button.current.getBoundingClientRect().left
    setRoom(Math.max(0, Math.floor(window.innerWidth - left - EDGE_PX)))
  }, [open])
  // The document listeners exist only while the popover is open.
  useEffect(() => {
    if (!open) return
    function onKeyDown(event: KeyboardEvent) {
      if (event.key !== 'Escape') return
      close()
      button.current?.focus()
    }
    function onPointerDown(event: PointerEvent) {
      if (event.target instanceof Node && wrapper.current?.contains(event.target)) return
      close()
    }
    document.addEventListener('keydown', onKeyDown)
    document.addEventListener('pointerdown', onPointerDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
      document.removeEventListener('pointerdown', onPointerDown)
    }
  }, [open, close])
  async function copyCommand() {
    dropPendingCopy()
    const current = attempt.current
    setCopyState('idle')
    try {
      await navigator.clipboard.writeText(command)
    } catch {
      if (attempt.current === current) setCopyState('failed')
      return
    }
    if (attempt.current !== current) return
    setCopyState('copied')
    timer.current = setTimeout(() => setCopyState('idle'), COPIED_MS)
  }
  return (
    <span ref={wrapper} className="relative inline-block align-middle">
      <button
        ref={button}
        type="button"
        aria-label={label}
        aria-expanded={open}
        aria-controls={popoverId}
        onClick={() => (open ? close() : setOpen(true))}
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
          style={room === undefined ? undefined : { maxWidth: `min(32rem, ${room}px)` }}
          className="absolute left-0 top-full z-20 mt-1 w-max max-w-[min(32rem,90vw)] rounded border border-neutral-300 bg-white p-2 shadow-md"
        >
          <div className="flex items-center gap-2">
            <div
              title={command}
              className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-pre rounded bg-neutral-100 px-2 py-1 font-mono text-xs text-neutral-900"
            >
              {command}
            </div>
            <button
              type="button"
              onClick={() => void copyCommand()}
              className="shrink-0 rounded border border-neutral-300 px-2 py-0.5 text-xs text-neutral-900 hover:bg-neutral-100"
            >
              {copyState === 'copied' ? 'Copied' : 'Copy'}
            </button>
          </div>
          {copyState === 'failed' && (
            <p role="alert" className="mt-2 text-xs text-red-700">
              Copy failed: select the command and copy it
            </p>
          )}
        </div>
      )}
    </span>
  )
}
