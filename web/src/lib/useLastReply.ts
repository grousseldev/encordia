// The last Reply of a session's main agent, what the engine takes as a
// step's deliverable, read from its Timeline (`useMainTimeline`, refreshed
// live by `live.ts` as long as the session is on screen).

import { lastReply } from './timeline'
import { useMainTimeline } from './useMainTimeline'

/** `loading` until the Timeline is known; `ready` with a `null` reply when
 * the session is not in the Archive yet or has no Reply. */
export interface LastReply {
  status: 'loading' | 'error' | 'ready'
  reply: string | null
}

/** `sessionId` is `null` while the Source has not named the session yet. */
export function useLastReply(source: string, sessionId: string | null): LastReply {
  const timeline = useMainTimeline(source, sessionId)
  switch (timeline.status) {
    case 'loading':
    case 'error':
      return { status: timeline.status, reply: null }
    case 'missing':
      return { status: 'ready', reply: null }
    case 'ready':
      return { status: 'ready', reply: lastReply(timeline.entries) }
  }
}
