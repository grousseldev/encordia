// The project list's table and its empty states (spec #63): one row per
// project, most recent activity first (the API's own order). Loading, the
// error message, the "Show hidden" checkbox and the "Add project" form
// belong to the page around it (`ProjectListPage`).

import { Link, useNavigate } from 'react-router'
import type { ProjectRow } from '../bindings/ProjectRow'
import { CostText } from './CostText'
import { EmptyState } from './EmptyState'
import { formatProject, formatTimestamp, projectPath } from '../lib/format'

export interface ProjectListProps {
  projects: ProjectRow[]
  /** Whether hidden projects are listed (marked "hidden") or left out. */
  showHidden: boolean
}

export function ProjectList({ projects, showHidden }: ProjectListProps) {
  const navigate = useNavigate()
  const shown = showHidden ? projects : projects.filter((project) => !project.hidden)

  if (projects.length === 0) {
    return (
      <EmptyState className="mt-6">
        No project yet. A project appears here as serve indexes the first session run in it, or when
        you type a directory in Add project.
      </EmptyState>
    )
  }

  if (shown.length === 0) {
    return (
      <EmptyState className="mt-6">
        Every project is hidden. Tick Show hidden to list them again.
      </EmptyState>
    )
  }

  return (
    <table className="mt-6 w-full border-collapse text-left text-sm">
      <thead>
        <tr className="border-b border-border">
          <th className="py-2 pr-4 font-medium">Project</th>
          <th className="py-2 pr-4 font-medium">Root</th>
          <th className="py-2 pr-4 font-medium">Sessions</th>
          <th className="py-2 pr-4 font-medium">Last activity</th>
          <th className="py-2 pr-4 font-medium">Cost</th>
        </tr>
      </thead>
      <tbody>
        {shown.map((project) => {
          const path = projectPath(project.id)
          return (
            <tr
              key={project.id ?? 'none'}
              onClick={() => navigate(path)}
              className="cursor-pointer border-b border-border/50 hover:bg-surface-2"
            >
              <td className="py-2 pr-4">
                <Link to={path} onClick={(event) => event.stopPropagation()} className="underline">
                  {formatProject(project.root)}
                </Link>
                {project.hidden && (
                  <span className="ml-2 rounded bg-muted/15 px-1.5 py-0.5 text-xs text-muted">
                    hidden
                  </span>
                )}
              </td>
              <td className="py-2 pr-4 text-muted">{project.root ?? ''}</td>
              <td className="py-2 pr-4">{project.session_count}</td>
              <td className="py-2 pr-4">{formatTimestamp(project.last_activity)}</td>
              <td className="py-2 pr-4"><CostText cost={project.cost} /></td>
            </tr>
          )
        })}
      </tbody>
    </table>
  )
}
