// The `/` route: every archived session, most recently started first (the
// API's own order), one row per session (spec #46).

import { useQuery } from '@tanstack/react-query'
import { useNavigate } from 'react-router'
import { fetchSessions, sessionKeys } from '../lib/api'
import { formatCost, formatDuration, formatProject } from '../lib/format'

export function SessionListPage() {
  const navigate = useNavigate()
  const { data, isPending, isError } = useQuery({
    queryKey: sessionKeys.list(),
    queryFn: fetchSessions,
  })

  return (
    <main className="mx-auto max-w-5xl p-8">
      <h1 className="text-2xl font-semibold">vibetrace</h1>
      <p className="mt-2 text-neutral-500">Local observability for AI-assisted dev workflows.</p>

      {isPending && <p className="mt-6 text-neutral-500">Loading sessions…</p>}

      {isError && (
        <p className="mt-6 text-red-600">Could not load the session list. Retrying…</p>
      )}

      {data && data.length === 0 && (
        <p className="mt-6 text-neutral-500">
          No session yet. Run a coding agent: its sessions show up here as serve indexes them.
        </p>
      )}

      {data && data.length > 0 && (
        <table className="mt-6 w-full border-collapse text-left text-sm">
          <thead>
            <tr className="border-b border-neutral-300">
              <th className="py-2 pr-4 font-medium">Source</th>
              <th className="py-2 pr-4 font-medium">Project</th>
              <th className="py-2 pr-4 font-medium">Start</th>
              <th className="py-2 pr-4 font-medium">Duration</th>
              <th className="py-2 pr-4 font-medium">Model</th>
              <th className="py-2 pr-4 font-medium">Agents</th>
              <th className="py-2 pr-4 font-medium">Cost</th>
            </tr>
          </thead>
          <tbody>
            {data.map((row) => (
              <tr
                key={`${row.source}/${row.session_id}`}
                onClick={() =>
                  navigate(
                    `/sessions/${encodeURIComponent(row.source)}/${encodeURIComponent(row.session_id)}`,
                  )
                }
                className="cursor-pointer border-b border-neutral-100 hover:bg-neutral-50"
              >
                <td className="py-2 pr-4">
                  {row.source}
                  {row.parse_issue_count > 0 && (
                    <span
                      className="ml-2 rounded bg-amber-100 px-1.5 py-0.5 text-xs text-amber-800"
                      title={`${row.parse_issue_count} parse issue(s)`}
                    >
                      parse issues
                    </span>
                  )}
                </td>
                <td className="py-2 pr-4" title={row.cwd ?? undefined}>
                  {formatProject(row.cwd)}
                </td>
                <td className="py-2 pr-4">
                  {row.started_at ? new Date(row.started_at).toLocaleString() : '?'}
                </td>
                <td className="py-2 pr-4">{formatDuration(row.started_at, row.ended_at)}</td>
                <td className="py-2 pr-4">{row.main_agent_model ?? '?'}</td>
                <td className="py-2 pr-4">{row.agent_count}</td>
                <td className="py-2 pr-4">{formatCost(row.cost)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </main>
  )
}
