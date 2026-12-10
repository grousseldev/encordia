// One project's group of rows in a Home block: a heading line, then the rows.
// The group folds: a click anywhere on the heading line toggles it, except on
// the project's link, which only navigates; the chevron at the end of the line
// is the keyboard's way in. When folded the line also shows the optional
// `summary`. The rows are always rendered, `hidden` when folded. The state is
// local: it is not kept across reloads. The `warning` tone tints the heading
// amber, for the block of Triggers needing review.

import { useId, useState, type ReactNode } from 'react'
import { Link } from 'react-router'
import { projectPath } from '../lib/format'

export interface ProjectGroupProps {
  project: { id: number; name: string }
  defaultOpen: boolean
  /** Shown in the heading line only while the group is folded. */
  summary?: ReactNode
  count?: number
  tone?: 'neutral' | 'warning'
  children: ReactNode
}

const TONES = {
  neutral: {
    row: 'bg-surface-2 hover:bg-border/40',
    divider: 'border-b border-border',
    count: 'border-border',
  },
  warning: {
    row: 'bg-warning/10 hover:bg-warning/20',
    divider: 'border-b border-warning/30',
    count: 'border-warning/30',
  },
}

export function ProjectGroup({
  project,
  defaultOpen,
  summary,
  count,
  tone = 'neutral',
  children,
}: ProjectGroupProps) {
  const [open, setOpen] = useState(defaultOpen)
  const contentId = useId()
  const classes = TONES[tone]
  return (
    <div>
      <div
        className={`flex cursor-pointer items-center gap-2 px-3 py-1.5 text-sm ${classes.row} ${open ? classes.divider : ''}`}
        onClick={() => setOpen(!open)}
      >
        <h3 className="flex items-center gap-2 font-display leading-5 font-semibold text-text">
          <Link
            to={projectPath(project.id)}
            className="hover:underline"
            onClick={(event) => event.stopPropagation()}
          >
            {project.name}
          </Link>
          {count !== undefined && (
            <span
              className={`inline-flex h-4 items-center rounded-full border px-1.5 text-xs leading-none font-normal tabular-nums text-muted ${classes.count}`}
            >
              <span className="sr-only"> (</span>
              {count}
              <span className="sr-only">)</span>
            </span>
          )}
        </h3>
        {!open && summary}
        <button
          type="button"
          aria-expanded={open}
          aria-controls={contentId}
          aria-label={`${open ? 'Fold' : 'Unfold'} ${project.name}`}
          className="ml-auto flex items-center rounded p-0.5 text-muted hover:text-text"
        >
          <svg
            viewBox="0 0 24 24"
            aria-hidden="true"
            className={`h-4 w-4 fill-none stroke-current stroke-[1.8] transition-transform ${open ? 'rotate-90' : ''}`}
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M9 6l6 6-6 6" />
          </svg>
        </button>
      </div>
      <div id={contentId} hidden={!open}>
        {children}
      </div>
    </div>
  )
}
