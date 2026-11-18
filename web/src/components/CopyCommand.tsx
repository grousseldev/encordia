// A command the user pastes in their own terminal (milestone 6m, ADR 0040,
// spec #371): an icon button that opens a speech-bubble popover centred just
// below it, with the command and a Copy button on one line. It knows nothing
// about `cd` or Workflows: the caller passes the text and the button's
// accessible name. With `openPath`, the popover also shows an "Open in VS
// Code" link under the command line (`vscodeUrl`, spec #491); without it, no
// link. The popover is a non-modal `role="dialog"` (no focus trap, the focus
// stays on the button), hand-made: no library, no `popover` attribute, no
// `Dialog` shell. No `document.execCommand('copy')` fallback: when the
// browser refuses, the command stays selectable.

import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import { vscodeUrl } from '../lib/vscodeUrl'

const COPIED_MS = 2000
// The gap kept between the popover and either edge of the window.
const EDGE_PX = 8
// The arrow keeps this far from the popover's corners.
const ARROW_INSET_PX = 12

export interface CopyCommandProps {
  /** The text to show and to copy. */
  command: string
  /** The accessible name of the button, and of the popover. */
  label: string
  /** A directory to open in VS Code: without it, no "Open in VS Code" link. */
  openPath?: string
}

type CopyState = 'idle' | 'copied' | 'failed'

/** Where the popover sits, in px: `left` from the wrapper, `arrow` from the popover. */
interface Placement {
  left: number
  arrow: number
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(value, max))
}

export function CopyCommand({ command, label, openPath }: CopyCommandProps) {
  const openUrl = openPath === undefined ? undefined : vscodeUrl(openPath)
  const popoverId = useId()
  const [open, setOpen] = useState(false)
  const [copyState, setCopyState] = useState<CopyState>('idle')
  const [placement, setPlacement] = useState<Placement | undefined>(undefined)
  const wrapper = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const popover = useRef<HTMLDivElement>(null)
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
  // The popover is centred on its button, its arrow pointing at it, and
  // shifted to stay inside the window when the button is near an edge. Its
  // width can change with the Copy state (Copied, the failure message).
  useLayoutEffect(() => {
    if (!open || !button.current || !wrapper.current || !popover.current) return
    const width = popover.current.offsetWidth
    const target = button.current.getBoundingClientRect()
    const centre = target.left + target.width / 2
    const left = clamp(centre - width / 2, EDGE_PX, Math.max(EDGE_PX, window.innerWidth - EDGE_PX - width))
    setPlacement({
      left: left - wrapper.current.getBoundingClientRect().left,
      arrow: clamp(centre - left, ARROW_INSET_PX, width - ARROW_INSET_PX),
    })
  }, [open, copyState, command])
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
        className="rounded p-0.5 text-muted hover:bg-surface-2 hover:text-text"
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
          <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
          <path d="M10.5 3.5v-.5a1.5 1.5 0 0 0-1.5-1.5H3A1.5 1.5 0 0 0 1.5 3v6A1.5 1.5 0 0 0 3 10.5h.5" />
        </svg>
      </button>
      {open && (
        <div
          ref={popover}
          id={popoverId}
          role="dialog"
          aria-label={label}
          style={{ left: placement?.left ?? 0 }}
          className="absolute top-full z-20 mt-2 w-max max-w-[min(32rem,calc(100vw-16px))] rounded-lg border border-border bg-surface-2 p-2 shadow-md"
        >
          <span
            data-arrow
            aria-hidden="true"
            style={{ left: placement?.arrow ?? ARROW_INSET_PX }}
            className="absolute -top-[6px] -ml-[5px] h-2.5 w-2.5 rotate-45 border-l border-t border-border bg-surface-2"
          />
          <div className="flex items-center gap-2">
            <div
              title={command}
              className="min-w-0 flex-1 overflow-hidden text-ellipsis whitespace-pre rounded bg-surface-2 px-2 py-1 font-mono text-xs text-text"
            >
              {command}
            </div>
            <button
              type="button"
              onClick={() => void copyCommand()}
              className="shrink-0 rounded border border-border px-2 py-0.5 text-xs text-text hover:bg-surface-2"
            >
              {copyState === 'copied' ? 'Copied' : 'Copy'}
            </button>
          </div>
          {openUrl !== undefined && (
            <a
              href={openUrl}
              className="mt-2 inline-flex items-center gap-1.5 rounded border border-border px-2 py-0.5 text-xs text-text hover:bg-surface-2"
            >
              <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
                <path fill="#0065a9" d="M11.6 1.3 6.3 6.2 3.2 3.9 2 4.5v7l1.2.6 3.1-2.3 5.3 4.9 2.4-1.1V2.4z" />
                <path fill="#007acc" d="M11.6 1.3v13.4l2.4-1.1V2.4z" />
                <path fill="#1f9cf0" d="M11.6 4.7 6.3 8l5.3 3.3z" />
              </svg>
              Open in VS Code
            </a>
          )}
          {copyState === 'failed' && (
            <p role="alert" className="mt-2 text-xs text-error">
              Copy failed: select the command and copy it
            </p>
          )}
        </div>
      )}
    </span>
  )
}
