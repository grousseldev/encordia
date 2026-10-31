// A session's Agent graph (spec #46) with its side panel (spec #49), fed by
// the session detail query, on the session page. The caller owns the
// selected agent (the URL's `?agent=`), the panel's tab (`?tab=`) and
// whether the panel is shown. The Diff tab's Directory diff (spec #298) is
// read only while that tab is displayed.

import { useQuery } from '@tanstack/react-query'
import { useCallback, useEffect, useState, type ReactNode } from 'react'
import { fetchAgentTimeline, fetchSessionBlob, sessionKeys } from '../lib/api'
import { sessionToGraph } from '../lib/graph'
import { layoutGraph, type LaidOutGraph } from '../lib/layout'
import { findSelectedAgent } from '../lib/selection'
import { type SessionPanelTab } from '../lib/sessionPanelTab'
import { sourceLabel } from '../lib/terminal'
import { useDirectoryDiff } from '../lib/useDirectoryDiff'
import { useSessionDetail } from '../lib/useSessionDetail'
import { DetailPanel } from './DetailPanel'
import { FlowGraph } from './FlowGraph'

export interface SessionGraphViewProps {
  source: string
  sessionId: string
  selectedAgentId: string | null
  onSelectAgent: (agentId: string | null) => void
  /** Whether the side panel is shown; the graph fills the width otherwise. */
  detailOpen: boolean
  /** The side panel's tab, Details by default, and its change. */
  tab?: SessionPanelTab
  onSelectTab?: (tab: SessionPanelTab) => void
  /** Shown in place of the graph while the API answers `404` for the
   * session (the session page shows its own page for that). */
  notFound?: ReactNode
}

export function SessionGraphView({
  source,
  sessionId,
  selectedAgentId,
  onSelectAgent,
  detailOpen,
  tab = 'details',
  onSelectTab = () => {},
  notFound = null,
}: SessionGraphViewProps) {
  const { data, isPending, isError } = useSessionDetail(source, sessionId)
  const diff = useDirectoryDiff(source, sessionId, detailOpen && tab === 'diff')
  const loadBlob = useCallback(
    (sha: string) => fetchSessionBlob(source, sessionId, sha),
    [source, sessionId],
  )

  const graphKey = `${source}/${sessionId}`
  const [laidOut, setLaidOut] = useState<{ key: string; graph: LaidOutGraph } | null>(null)
  // Stale key (a different session just opened): treated as "not laid out
  // yet" during render rather than cleared from an effect, so a session
  // switch never shows through the previous session's graph.
  const currentLaidOut = laidOut?.key === graphKey ? laidOut.graph : null

  useEffect(() => {
    if (!data?.found) return
    let cancelled = false
    const graph = sessionToGraph(
      data.detail.session,
      data.detail.agent_costs,
      data.detail.agent_stats,
    )
    layoutGraph(graph).then((result) => {
      if (!cancelled) setLaidOut({ key: graphKey, graph: result })
    })
    return () => {
      cancelled = true
    }
  }, [data, graphKey])

  const selectedAgent = data?.found ? findSelectedAgent(data.detail.session, selectedAgentId) : null
  const selectionIsStale = data?.found === true && selectedAgentId !== null && selectedAgent === null

  // Runs only once an agent is selected: the query key nests under the
  // session detail key (`sessionKeys.agent`), so `live.ts`'s prefix-match
  // invalidation of the open session also refetches this Timeline.
  const {
    data: timelineData,
    isPending: timelineIsPending,
    isError: timelineIsError,
  } = useQuery({
    queryKey: sessionKeys.agent(source, sessionId, selectedAgent?.id ?? ''),
    queryFn: () => fetchAgentTimeline(source, sessionId, selectedAgent?.id ?? ''),
    enabled: selectedAgent !== null,
  })
  const timelineNotFound = timelineData !== undefined && !timelineData.found

  // An `?agent=` naming no agent of the session (a stale link, or an agent
  // gone after a live refresh) is cleared, as a background click would
  // (spec #46); the panel shows the session summary meanwhile.
  useEffect(() => {
    if (selectionIsStale) onSelectAgent(null)
  }, [selectionIsStale, onSelectAgent])

  // A selected agent whose Timeline 404s (the agent itself is gone, e.g.
  // a race with a live refresh) is treated like a stale selection: the
  // panel falls back to the session summary once the selection is cleared.
  useEffect(() => {
    if (timelineNotFound) onSelectAgent(null)
  }, [timelineNotFound, onSelectAgent])

  return (
    <div className="flex min-h-0 min-w-0 flex-1">
      <div className="min-h-0 min-w-0 flex-1">
        {isPending && <p className="p-8 text-neutral-500">Loading session…</p>}
        {isError && <p className="p-8 text-red-600">Could not load this session. Retrying…</p>}
        {data && !data.found && notFound}
        {currentLaidOut && (
          <FlowGraph
            graphKey={graphKey}
            nodes={currentLaidOut.nodes}
            edges={currentLaidOut.edges}
            selectedId={selectedAgentId}
            onSelect={onSelectAgent}
          />
        )}
      </div>
      {detailOpen && data?.found && (
        <DetailPanel
          session={data.detail.session}
          agentCosts={data.detail.agent_costs}
          agentStats={data.detail.agent_stats}
          agentContextWindows={data.detail.agent_context_windows}
          totalCost={data.detail.total_cost}
          sourceName={sourceLabel(source)}
          selectedAgent={selectedAgent}
          timeline={{ isPending: timelineIsPending, isError: timelineIsError, result: timelineData }}
          onSelectAgent={onSelectAgent}
          tab={tab}
          onSelectTab={onSelectTab}
          diff={diff}
          loadBlob={loadBlob}
        />
      )}
    </div>
  )
}
