// The last Reply of a session's main agent, what the engine takes as a
// step's deliverable: the session detail names the main agent (the one with
// no parent), the agent endpoint gives its Timeline. Both queries sit under
// the session's detail key (`sessionKeys`), so `live.ts` refreshes them on
// a `session-change` naming the session, on a resync and on a reconnection
// as long as the session is on screen.

import { useQuery } from '@tanstack/react-query'
import { fetchAgentTimeline, sessionKeys } from './api'
import { lastReply } from './timeline'
import { useSessionDetail } from './useSessionDetail'

/** `loading` until the Timeline is known; `ready` with a `null` reply when
 * the session is not in the Archive yet or has no Reply. */
export interface LastReply {
  status: 'loading' | 'error' | 'ready'
  reply: string | null
}

/** `sessionId` is `null` while the Source has not named the session yet. */
export function useLastReply(source: string, sessionId: string | null): LastReply {
  const detail = useSessionDetail(source, sessionId ?? undefined)
  const mainAgentId = detail.data?.found
    ? (detail.data.detail.session.agents.find((agent) => agent.parent_id === null)?.id ?? null)
    : null

  const timeline = useQuery({
    queryKey: sessionKeys.agent(source, sessionId ?? '', mainAgentId ?? ''),
    queryFn: () => fetchAgentTimeline(source, sessionId ?? '', mainAgentId ?? ''),
    enabled: sessionId !== null && mainAgentId !== null,
  })

  if (sessionId === null) return { status: 'ready', reply: null }
  if (detail.isError) return { status: 'error', reply: null }
  if (detail.isPending) return { status: 'loading', reply: null }
  if (mainAgentId === null) return { status: 'ready', reply: null }
  if (timeline.isError) return { status: 'error', reply: null }
  if (timeline.isPending) return { status: 'loading', reply: null }
  return {
    status: 'ready',
    reply: timeline.data.found ? lastReply(timeline.data.timeline.timeline) : null,
  }
}
