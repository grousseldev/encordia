// One project's group of rows in a Home block: a heading line, then the rows.
// The group folds: a click anywhere on the heading line toggles it, except on
// the project's link, which only navigates; the chevron at the end of the line
// is the keyboard's way in. When folded the line also shows the optional
// `summary`. The rows are always rendered, `hidden` when folded. The state is
// local: it is not kept across reloads.

import { useId, useState, type ReactNode } from 'react'
import { Link } from 'react-router'
import { projectPath } from '../lib/format'

export interface ProjectGroupProps {
  project: { id: number; name: string }
  defaultOpen: boolean
  /** Shown in the heading line only while the group is folded. */
  summary?: ReactNode
  count?: number
  children: ReactNode
}

export function ProjectGroup({ project, defaultOpen, summary, count, children }: ProjectGroupProps) {
  const [open, setOpen] = useState(defaultOpen)
  const contentId = useId()
  return (
    <div>
      <div
        className="flex cursor-pointer items-center gap-2 bg-muted/15 px-3 py-1 text-sm font-medium"
        onClick={() => setOpen(!open)}
      >
        <h3>
          <Link
            to={projectPath(project.id)}
            className="underline"
            onClick={(event) => event.stopPropagation()}
          >
            {project.name}
          </Link>
          {count !== undefined && <span className="ml-1 text-muted">{`(${count})`}</span>}
        </h3>
        {!open && summary}
        <button
          type="button"
          aria-expanded={open}
          aria-controls={contentId}
          aria-label={`${open ? 'Fold' : 'Unfold'} ${project.name}`}
          className="ml-auto"
        >
          {open ? '▾' : '▸'}
        </button>
      </div>
      <div id={contentId} hidden={!open}>
        {children}
      </div>
    </div>
  )
}
