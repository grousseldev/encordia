// A dropdown to pick several values: a button ("Areas", "Areas (2)") opening
// a popover with one checkbox per option. Escape and a pointerdown outside
// close it; the document listeners exist only while it is open.

import { useEffect, useId, useRef, useState } from 'react'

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
  const popoverId = useId()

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
          id={popoverId}
          role="group"
          aria-label={label}
          className="absolute left-0 top-full z-20 mt-1 max-h-60 min-w-40 overflow-y-auto rounded border border-border bg-surface-2 p-2 shadow-md"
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
