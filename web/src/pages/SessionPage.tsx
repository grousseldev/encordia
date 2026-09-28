// The `/sessions/{source}/{sessionId}` route: the session's Agent graph
// (spec #46) with the side panel (spec #49): an agent's full detail when
// `?agent=<id>` selects a node, else the session summary.

import { useQuery } from '@tanstack/react-query'
import { useCallback, useEffect, useState } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { AgentGraph } from '../components/AgentGraph'
import { DetailPanel } from '../components/DetailPanel'
import { fetchSessionDetail, sessionKeys } from '../lib/api'
import { sessionToGraph } from '../lib/graph'
import { layoutGraph, type LaidOutGraph } from '../lib/layout'
import { selectAgent as resolveSelectedAgent } from '../lib/selection'

export function SessionPage() {
  const { source, sessionId } = useParams<{ source: string; sessionId: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedAgentId = searchParams.get('agent')

  const { data, isPending, isError } = useQuery({
    queryKey: sessionKeys.detail(source ?? '', sessionId ?? ''),
    queryFn: () => fetchSessionDetail(source ?? '', sessionId ?? ''),
    enabled: source !== undefined && sessionId !== undefined,
  })

  const graphKey = `${source}/${sessionId}`
  const [laidOut, setLaidOut] = useState<{ key: string; graph: LaidOutGraph } | null>(null)
  // Stale key (a different session just opened): treated as "not laid out
  // yet" during render rather than cleared from an effect, so a session
  // switch never shows through the previous session's graph.
  const currentLaidOut = laidOut?.key === graphKey ? laidOut.graph : null

  useEffect(() => {
    if (!data?.found) return
    let cancelled = false
    const graph = sessionToGraph(data.detail.session, data.detail.agent_costs)
    layoutGraph(graph).then((result) => {
      if (!cancelled) setLaidOut({ key: graphKey, graph: result })
    })
    return () => {
      cancelled = true
    }
  }, [data, graphKey])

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

  const selectedAgent = data?.found
    ? resolveSelectedAgent(data.detail.session, selectedAgentId)
    : null
  const selectionIsStale = data?.found === true && selectedAgentId !== null && selectedAgent === null

  // An `?agent=` naming no agent of the session (a stale link, or an agent
  // gone after a live refresh) is cleared, as a background click would
  // (spec #46); the panel shows the session summary meanwhile.
  useEffect(() => {
    if (selectionIsStale) selectAgent(null)
  }, [selectionIsStale, selectAgent])

  if (data && !data.found) {
    return (
      <main className="mx-auto max-w-3xl p-8">
        <h1 className="text-2xl font-semibold">Session not found</h1>
        <p className="mt-2 text-neutral-500">
          No session {sessionId} under source {source}.
        </p>
        <p className="mt-4">
          <Link to="/" className="underline">
            Back to the session list
          </Link>
        </p>
      </main>
    )
  }

  return (
    <div className="flex h-screen flex-col">
      <header className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
        <Link to="/" className="text-sm underline">
          ← Sessions
        </Link>
        <span className="text-sm text-neutral-500">
          {source} / {sessionId}
        </span>
      </header>

      <div className="flex min-h-0 flex-1">
        <div className="min-h-0 flex-1">
          {isPending && <p className="p-8 text-neutral-500">Loading session…</p>}
          {isError && (
            <p className="p-8 text-red-600">Could not load this session. Retrying…</p>
          )}
          {currentLaidOut && (
            <AgentGraph
              graphKey={graphKey}
              nodes={currentLaidOut.nodes}
              edges={currentLaidOut.edges}
              selectedAgentId={selectedAgentId}
              onSelectAgent={selectAgent}
            />
          )}
        </div>
        {data?.found && (
          <DetailPanel
            session={data.detail.session}
            agentCosts={data.detail.agent_costs}
            totalCost={data.detail.total_cost}
            sourceName={source ?? '?'}
            selectedAgent={selectedAgent}
          />
        )}
      </div>
    </div>
  )
}
