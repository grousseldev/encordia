// The Timeline of a session's main agent (the one with no parent): the
// session detail names it, the agent endpoint gives its entries. Shared by
// the deliverable preview (`useLastReply`) and the Session tab of the
// Workflow page's step panel. Both queries sit under the session's detail
// key (`sessionKeys`), so `live.ts` refreshes them on a `session-change`
// naming the session, on a resync and on a reconnection as long as the
// session is on screen.

import { useQuery } from '@tanstack/react-query'
import type { Session } from '../bindings/Session'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import { fetchAgentTimeline, sessionKeys } from './api'
import { useSessionDetail } from './useSessionDetail'

/** `missing` when there is no session yet (`sessionId` `null`), or the
 * Archive does not hold it (or its main agent) yet. */
export type MainTimeline =
  | { status: 'loading' }
  | { status: 'error' }
  | { status: 'missing' }
  | { status: 'ready'; session: Session; agentId: string; entries: TimelineEntry[] }

/** `sessionId` is `null` while the Source has not named the session yet, or
 * when the caller does not want the Timeline loaded. */
export function useMainTimeline(source: string, sessionId: string | null): MainTimeline {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  const session = detail.data?.found ? detail.data.detail.session : null
  const mainAgentId = session?.agents.find((agent) => agent.parent_id === null)?.id ?? null

  const timeline = useQuery({
    queryKey: sessionKeys.agent(source, sessionId ?? '', mainAgentId ?? ''),
    queryFn: () => fetchAgentTimeline(source, sessionId ?? '', mainAgentId ?? ''),
    enabled: sessionId !== null && mainAgentId !== null,
  })

  if (sessionId === null) return { status: 'missing' }
  if (detail.isError) return { status: 'error' }
  if (detail.isPending) return { status: 'loading' }
  if (session === null || mainAgentId === null) return { status: 'missing' }
  if (timeline.isError) return { status: 'error' }
  if (timeline.isPending) return { status: 'loading' }
  if (!timeline.data.found) return { status: 'missing' }
  return {
    status: 'ready',
    session,
    agentId: mainAgentId,
    entries: timeline.data.timeline.timeline,
  }
}
