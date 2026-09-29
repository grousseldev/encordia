// A project page's content (spec #63): the project's summary, its Hide or
// Unhide button, and its sessions. The data fetching and the hide mutation
// belong to the page around it (`ProjectPage`). Built as a plain component
// so part b can add the project's Terminals and a "New session" button
// next to the summary.

import { Link } from 'react-router'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import { formatCost, formatProject, formatTimestamp } from '../lib/format'
import { SessionTable } from './SessionTable'

export interface ProjectViewProps {
  detail: ProjectDetail
  /** Hides (`true`) or unhides (`false`) the project. */
  onSetHidden: (hidden: boolean) => void
  /** A hide or unhide is on its way. */
  pending: boolean
  /** Why the last hide or unhide failed, if it did. */
  error?: string | null
}

export function ProjectView({ detail, onSetHidden, pending, error = null }: ProjectViewProps) {
  const { project, sessions } = detail
  const count = project.session_count
  const canHide = project.id !== null

  return (
    <main className="mx-auto max-w-5xl p-8">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold">
            {formatProject(project.root)}
            {project.hidden && (
              <span className="ml-3 rounded bg-neutral-200 px-1.5 py-0.5 align-middle text-xs font-normal text-neutral-700">
                hidden
              </span>
            )}
          </h1>
          {project.root !== null && <p className="mt-1 text-neutral-500">{project.root}</p>}
        </div>
        {canHide && (
          <button
            type="button"
            disabled={pending}
            onClick={() => onSetHidden(!project.hidden)}
            className="shrink-0 rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
          >
            {project.hidden ? 'Unhide project' : 'Hide project'}
          </button>
        )}
      </div>
      {error !== null && <p className="mt-2 text-red-600">{error}</p>}

      <p className="mt-4 flex gap-6 text-sm">
        <span>{`${count} session${count === 1 ? '' : 's'}`}</span>
        <span>{`Last activity ${formatTimestamp(project.last_activity)}`}</span>
        <span>{`Cost ${formatCost(project.cost)}`}</span>
      </p>

      {sessions.length === 0 ? (
        <p className="mt-6 text-neutral-500">
          No session in this project yet. Sessions run in it show up here as serve indexes them.
        </p>
      ) : (
        <SessionTable rows={sessions} showProject={false} />
      )}
    </main>
  )
}

/** A project id (or a stale link) the API answered `404` for: told apart
 * from an empty project. */
export function ProjectNotFound({ projectId }: { projectId: string }) {
  return (
    <main className="mx-auto max-w-3xl p-8">
      <h1 className="text-2xl font-semibold">Project not found</h1>
      <p className="mt-2 text-neutral-500">No project {projectId}.</p>
      <p className="mt-4">
        <Link to="/" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
