// The session table shared by the flat session list (`/sessions`, with the
// Project column) and the project page (without it): same columns, same
// order, one row per session, most recently started first (the API's own
// order). A row opens the session page.

import { Link, useNavigate } from 'react-router'
import type { SessionRow } from '../bindings/SessionRow'
import { CostText } from './CostText'
import {
  formatDuration,
  formatProject,
  formatTimestamp,
  projectPath,
  sessionPath,
} from '../lib/format'
import { sourceLabel } from '../lib/terminal'
import { LaunchedMark } from './LaunchedMark'
import { TriggerCheckBadge } from './TriggerCheckBadge'
import { WorkflowBadge } from './WorkflowBadge'

export interface SessionTableProps {
  rows: SessionRow[]
  /** The Project column: the project's name, linked to its page. The
   * project page leaves it out, every row being that project's. */
  showProject: boolean
}

export function SessionTable({ rows, showProject }: SessionTableProps) {
  const navigate = useNavigate()

  return (
    <table className="mt-6 w-full border-collapse text-left text-sm">
      <thead>
        <tr className="border-b border-neutral-300">
          <th className="py-2 pr-4 font-medium">Source</th>
          {showProject && <th className="py-2 pr-4 font-medium">Project</th>}
          <th className="py-2 pr-4 font-medium">Start</th>
          <th className="py-2 pr-4 font-medium">Duration</th>
          <th className="py-2 pr-4 font-medium">Model</th>
          <th className="py-2 pr-4 font-medium">Agents</th>
          <th className="py-2 pr-4 font-medium">Cost</th>
        </tr>
      </thead>
      <tbody>
        {rows.map((row) => {
          const worktree = row.project?.worktree ?? null
          const badge = worktree !== null && (
            <span className="ml-2 rounded bg-sky-100 px-1.5 py-0.5 text-xs text-sky-800">
              {`worktree ${worktree}`}
            </span>
          )
          return (
            <tr
              key={`${row.source}/${row.session_id}`}
              onClick={() => navigate(sessionPath(row.source, row.session_id))}
              title={row.cwd ?? undefined}
              className="cursor-pointer border-b border-neutral-100 hover:bg-neutral-50"
            >
              <td className="py-2 pr-4">
                {sourceLabel(row.source)}
                {row.parse_issue_count > 0 && (
                  <span
                    className="ml-2 rounded bg-amber-100 px-1.5 py-0.5 text-xs text-amber-800"
                    title={`${row.parse_issue_count} parse issue(s)`}
                  >
                    parse issues
                  </span>
                )}
                <LaunchedMark launched={row.launched} name={row.name} />
                <WorkflowBadge workflow={row.workflow} />
                <TriggerCheckBadge check={row.trigger_check} />
                {!showProject && badge}
              </td>
              {showProject && (
                <td className="py-2 pr-4">
                  <Link
                    to={projectPath(row.project?.id ?? null)}
                    onClick={(event) => event.stopPropagation()}
                    className="underline"
                  >
                    {formatProject(row.project?.root ?? null)}
                  </Link>
                  {badge}
                </td>
              )}
              <td className="py-2 pr-4">{formatTimestamp(row.started_at)}</td>
              <td className="py-2 pr-4">{formatDuration(row.started_at, row.ended_at)}</td>
              <td className="py-2 pr-4">{row.main_agent_model ?? '?'}</td>
              <td className="py-2 pr-4">{row.agent_count}</td>
              <td className="py-2 pr-4"><CostText cost={row.cost} /></td>
            </tr>
          )
        })}
      </tbody>
    </table>
  )
}
