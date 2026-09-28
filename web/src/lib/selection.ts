// The session page's selected agent, pure (spec #46/#49): from the
// `?agent=` value and the session detail, the selected agent or none. An
// id that matches no agent of the session (a stale link, or a selection
// left over from before a live refresh) resolves to none rather than
// throwing, so the panel falls back to the session summary.

import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'

export function findSelectedAgent(session: Session, agentId: string | null): Agent | null {
  if (agentId === null) return null
  return session.agents.find((agent) => agent.id === agentId) ?? null
}
