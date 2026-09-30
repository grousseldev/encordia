// The `/sessions/{source}/{sessionId}` route: the session's Agent graph
// (spec #46) with the side panel (spec #49): an agent's full detail when
// `?agent=<id>` selects a node, else the session summary.

import { useCallback } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { LaunchedMark } from '../components/LaunchedMark'
import { SessionGraphView } from '../components/SessionGraphView'
import { formatProject, projectPath } from '../lib/format'
import { useSessionDetail } from '../lib/useSessionDetail'

export function SessionPage() {
  const { source, sessionId } = useParams<{ source: string; sessionId: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedAgentId = searchParams.get('agent')

  const { data } = useSessionDetail(source, sessionId)

  const selectAgent = useCallback(
    (agentId: string | null) => {
      setSearchParams(
        (previous) => {
          const next = new URLSearchParams(previous)
          if (agentId) {
            next.set('agent', agentId)
          } else {
            next.delete('agent')
          }
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams],
  )

  if (data && !data.found) {
    return (
      <main className="mx-auto max-w-3xl p-8">
        <h1 className="text-2xl font-semibold">Session not found</h1>
        <p className="mt-2 text-neutral-500">
          No session {sessionId} under source {source}.
        </p>
        <p className="mt-4">
          <Link to="/sessions" className="underline">
            Back to the session list
          </Link>
        </p>
      </main>
    )
  }

  // Back to where the session belongs: its project page. Until the session
  // has loaded, its project is not known yet: the flat list stands in.
  const backLink = data?.found
    ? {
        to: projectPath(data.detail.project?.id ?? null),
        label: `← ${formatProject(data.detail.project?.root ?? null)}`,
      }
    : { to: '/sessions', label: '← Sessions' }

  return (
    <div className="flex h-full flex-col">
      <header className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
        <Link to={backLink.to} className="text-sm underline">
          {backLink.label}
        </Link>
        <span className="text-sm text-neutral-500">
          {source} / {sessionId}
        </span>
        {data?.found && (
          <span className="text-sm">
            <LaunchedMark launched={data.detail.launched} name={data.detail.name} />
          </span>
        )}
      </header>

      {source !== undefined && sessionId !== undefined && (
        <SessionGraphView
          source={source}
          sessionId={sessionId}
          selectedAgentId={selectedAgentId}
          onSelectAgent={selectAgent}
          detailOpen
        />
      )}
    </div>
  )
}
