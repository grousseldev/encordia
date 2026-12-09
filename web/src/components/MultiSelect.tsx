// A dropdown to pick several values: a button ("Areas", "Areas (2)") opening
// a popover with one checkbox per option. Escape and a pointerdown outside
// close it; the document listeners exist only while it is open. The popover is
// `position: fixed`, placed from the button's rectangle (below it, or above
// when there is more room there), so no ancestor `overflow` clips it.

import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'

const GAP = 4
const MARGIN = 8
const MAX_HEIGHT = 240
const MIN_WIDTH = 160

export interface MultiSelectProps {
  label: string
  options: string[]
  selected: string[]
  onChange: (next: string[]) => void
}

export function MultiSelect({ label, options, selected, onChange }: MultiSelectProps) {
  const [open, setOpen] = useState(false)
  const wrapper = useRef<HTMLSpanElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  const popover = useRef<HTMLDivElement>(null)
  const [placement, setPlacement] = useState<CSSProperties>()
  const popoverId = useId()

  useLayoutEffect(() => {
    if (!open) return
    function place() {
      if (!button.current) return
      const rect = button.current.getBoundingClientRect()
      const needed = Math.min(MAX_HEIGHT, (popover.current?.scrollHeight ?? 0) + 2)
      const below = window.innerHeight - rect.bottom - GAP
      const above = rect.top - GAP
      const openAbove = below < needed && above > below
      const space = openAbove ? above : below
      setPlacement({
        left: rect.left,
        ...(openAbove
          ? { bottom: window.innerHeight - rect.top + GAP }
          : { top: rect.bottom + GAP }),
        minWidth: Math.max(MIN_WIDTH, rect.width),
        maxHeight: Math.max(0, Math.min(MAX_HEIGHT, space - MARGIN)),
      })
    }
    place()
    window.addEventListener('resize', place)
    window.addEventListener('scroll', place, true)
    return () => {
      window.removeEventListener('resize', place)
      window.removeEventListener('scroll', place, true)
    }
  }, [open])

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

  const toggle = (option: string) =>
    onChange(
      selected.includes(option) ? selected.filter((name) => name !== option) : [...selected, option],
    )

  return (
    <span ref={wrapper} className="relative inline-block">
      <button
        ref={button}
        type="button"
        aria-haspopup="true"
        aria-expanded={open}
        aria-controls={popoverId}
        onClick={() => setOpen(!open)}
        className="rounded border border-border bg-surface px-2 py-1"
      >
        {selected.length === 0 ? label : `${label} (${selected.length})`}
      </button>
      {open && (
        <div
          ref={popover}
          id={popoverId}
          role="group"
          aria-label={label}
          style={{ position: 'fixed', ...placement }}
          className="z-30 overflow-y-auto rounded border border-border bg-surface-2 p-2 shadow-md"
        >
          {options.map((option) => (
            <label key={option} className="flex items-center gap-2 py-0.5">
              <input
                type="checkbox"
                checked={selected.includes(option)}
                onChange={() => toggle(option)}
              />
              {option}
            </label>
          ))}
        </div>
      )}
    </span>
  )
}
