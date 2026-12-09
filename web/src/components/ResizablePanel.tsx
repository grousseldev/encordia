// The side panel shared by the Session, Template, Workflow and Terminal pages
// (spec #189): an `<aside>` with a handle on its left edge. Dragging the
// handle (pointer events), or Left and Right on it once focused, changes the
// panel's width; a double-click gives the default back. Until the user
// drags, the panel keeps the CSS width its page gives (`defaultClassName`: a
// fixed or a percentage one, so a percentage still follows the window);
// after a drag the width is in px and kept in `localStorage`, one key per
// panel type. The bounds and the storage rules are in `lib/panelWidth.ts`.
// The caller's `minWidth` (px) must match the `min-w-*` of its
// `defaultClassName`, Tailwind needing literal class names.

import {
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useEffect,
  useRef,
  useState,
} from 'react'
import {
  type PanelKind,
  arrowWidth,
  browserStorage,
  clampWidth,
  clearStoredWidth,
  maxWidth,
  panelStorageKey,
  readStoredWidth,
  writeStoredWidth,
} from '../lib/panelWidth'

export interface ResizablePanelProps {
  kind: PanelKind
  /** The `id` of the `<aside>`, for an `aria-controls`. */
  id?: string
  /** The width classes of the panel until the user drags, `min-w-*` included. */
  defaultClassName: string
  /** The narrowest the panel gets, in px. */
  minWidth: number
  /** The other classes of the `<aside>`. */
  className?: string
  children: ReactNode
}

function windowWidth(): number {
  return typeof window === 'undefined' ? Number.POSITIVE_INFINITY : window.innerWidth
}

export function ResizablePanel({
  kind,
  id,
  defaultClassName,
  minWidth,
  className = '',
  children,
}: ResizablePanelProps) {
  const key = panelStorageKey(kind)
  // The width the user chose, null while the default CSS width applies.
  const [chosen, setChosen] = useState<number | null>(() => readStoredWidth(browserStorage(), key))
  const [viewport, setViewport] = useState(windowWidth)
  // The width the panel really has, for `aria-valuenow` while it is the default.
  const [measured, setMeasured] = useState(minWidth)
  const asideRef = useRef<HTMLElement>(null)
  const drag = useRef<{ startX: number; startWidth: number; width: number; moved: boolean } | null>(
    null,
  )

  useEffect(() => {
    const onResize = () => setViewport(window.innerWidth)
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [])

  useEffect(() => {
    const aside = asideRef.current
    if (aside === null) return
    const observer = new ResizeObserver(() => setMeasured(aside.offsetWidth))
    observer.observe(aside)
    return () => observer.disconnect()
  }, [])

  // A stored width a smaller window no longer holds is shown within bounds.
  const width = chosen === null ? null : clampWidth(chosen, minWidth, viewport)

  function keep(next: number) {
    setChosen(next)
    writeStoredWidth(browserStorage(), key, next)
  }

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    const aside = asideRef.current
    if (aside === null || event.button !== 0) return
    event.currentTarget.setPointerCapture(event.pointerId)
    const startWidth = aside.offsetWidth
    drag.current = { startX: event.clientX, startWidth, width: startWidth, moved: false }
  }

  function onPointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current
    if (current === null) return
    // The panel is on the right: dragging left widens it.
    current.width = clampWidth(
      current.startWidth + current.startX - event.clientX,
      minWidth,
      window.innerWidth,
    )
    current.moved = current.moved || event.clientX !== current.startX
    if (!current.moved) return
    setChosen(current.width)
  }

  function onPointerEnd(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current
    if (current === null) return
    drag.current = null
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId)
    }
    // A click without a move (to focus the handle) keeps the default width.
    if (current.moved) keep(current.width)
  }

  function onDoubleClick() {
    setChosen(null)
    clearStoredWidth(browserStorage(), key)
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
    event.preventDefault()
    const from = width ?? asideRef.current?.offsetWidth ?? measured
    keep(arrowWidth(from, event.key, minWidth, window.innerWidth))
  }

  return (
    <>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize panel"
        aria-valuenow={Math.round(width ?? measured)}
        aria-valuemin={minWidth}
        aria-valuemax={maxWidth(minWidth, viewport)}
        tabIndex={0}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerEnd}
        onPointerCancel={onPointerEnd}
        onDoubleClick={onDoubleClick}
        onKeyDown={onKeyDown}
        className="w-1 shrink-0 self-stretch cursor-col-resize touch-none bg-transparent hover:bg-border focus-visible:bg-accent focus-visible:outline-none"
      />
      <aside
        id={id}
        ref={asideRef}
        style={width === null ? undefined : { width }}
        className={`${defaultClassName} shrink-0 ${className}`}
      >
        {children}
      </aside>
    </>
  )
}
