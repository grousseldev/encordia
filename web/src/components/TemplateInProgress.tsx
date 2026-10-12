// The "In progress (N)" button of a template row on the project page (spec
// #236): it lists the template's Workflows that are still in progress, each
// one a link to its page, in a small panel under the button. The panel is
// local state: Escape or a click outside closes it. The Workflows are the
// ones `inProgressWorkflows` picked; there is no button for none, but the
// row keeps its column (`ProjectTemplates` places the empty cell).

import { useEffect, useRef, useState } from 'react'
import { Link } from 'react-router'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import type { WorkflowStatus } from '../bindings/WorkflowStatus'
import { workflowPath } from '../lib/format'

const DOT_COLORS: Partial<Record<WorkflowStatus, string>> = {
  running: 'bg-blue-500',
  waiting: 'bg-amber-500',
  stopped: 'bg-neutral-400',
}

/** The panel's rows: one per Workflow, in the order given, a status dot
 * (its colour, `title` and `aria-label` tell the status) and the name linking
 * to the Workflow's page. */
export function InProgressPanel({ workflows }: { workflows: WorkflowRow[] }) {
  return (
    <ul className="absolute right-0 z-10 mt-1 w-max max-w-xs rounded border border-neutral-200 bg-white py-1 shadow-md">
      {workflows.map((workflow) => (
        <li key={workflow.id} className="flex items-center gap-2 px-3 py-1">
          <span
            role="img"
            title={workflow.status}
            aria-label={workflow.status}
            className={`inline-block h-2.5 w-2.5 shrink-0 rounded-full ${DOT_COLORS[workflow.status] ?? 'bg-neutral-300'}`}
          />
          <Link to={workflowPath(workflow.id)} className="underline">
            {workflow.name}
          </Link>
        </li>
      ))}
    </ul>
  )
}

export function TemplateInProgress({ workflows }: { workflows: WorkflowRow[] }) {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLSpanElement>(null)

  useEffect(() => {
    if (!open) return
    function closeOnEscape(event: KeyboardEvent) {
      if (event.key === 'Escape') setOpen(false)
    }
    function closeOnOutsideClick(event: MouseEvent) {
      if (root.current !== null && !root.current.contains(event.target as Node)) setOpen(false)
    }
    document.addEventListener('keydown', closeOnEscape)
    document.addEventListener('mousedown', closeOnOutsideClick)
    return () => {
      document.removeEventListener('keydown', closeOnEscape)
      document.removeEventListener('mousedown', closeOnOutsideClick)
    }
  }, [open])

  return (
    <span ref={root} className="relative">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="whitespace-nowrap rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50"
      >
        {`In progress (${workflows.length})`}
      </button>
      {open && <InProgressPanel workflows={workflows} />}
    </span>
  )
}
