// Typed client for the read-only HTTP API `vibetrace serve` exposes
// (spec #39, #46). Both segments of a session URL are percent-encoded when
// built, on the way in here and when a screen links to a session.

import type { AgentTimeline } from '../bindings/AgentTimeline'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { SessionRow } from '../bindings/SessionRow'

export const sessionKeys = {
  list: () => ['sessions'] as const,
  detail: (source: string, sessionId: string) => ['sessions', source, sessionId] as const,
  /** Nested under `detail`, so TanStack Query's prefix match on the
   * detail key (`live.ts`'s `invalidateForEvent`) also invalidates the
   * open agent's Timeline on a session change (spec #54/#59). */
  agent: (source: string, sessionId: string, agentId: string) =>
    ['sessions', source, sessionId, 'agents', agentId] as const,
}

/** `GET /api/sessions`: every archived session, most recently started
 * first ([`archive::list_sessions`]'s own order). */
export async function fetchSessions(): Promise<SessionRow[]> {
  const response = await fetch('/api/sessions')
  if (!response.ok) {
    throw new Error(`GET /api/sessions failed: ${response.status}`)
  }
  return (await response.json()) as SessionRow[]
}

/** A `404` (unknown Source or session) is a distinct result, not a thrown
 * error: `SessionPage` shows a dedicated "not found" message for it, while
 * any other failure goes through TanStack Query's error state and default
 * retries. */
export type SessionDetailResult = { found: true; detail: SessionDetail } | { found: false }

/** `GET /api/sessions/{source}/{session_id}`. */
export async function fetchSessionDetail(
  source: string,
  sessionId: string,
): Promise<SessionDetailResult> {
  const response = await fetch(
    `/api/sessions/${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}`,
  )
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET /api/sessions/${source}/${sessionId} failed: ${response.status}`)
  }
  return { found: true, detail: (await response.json()) as SessionDetail }
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]. */
export type AgentTimelineResult = { found: true; timeline: AgentTimeline } | { found: false }

/** `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`. */
export async function fetchAgentTimeline(
  source: string,
  sessionId: string,
  agentId: string,
): Promise<AgentTimelineResult> {
  const response = await fetch(
    `/api/sessions/${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}/agents/${encodeURIComponent(agentId)}`,
  )
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(
      `GET /api/sessions/${source}/${sessionId}/agents/${agentId} failed: ${response.status}`,
    )
  }
  return { found: true, timeline: (await response.json()) as AgentTimeline }
}
