// A session's main agent: the one with no parent.

import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'

/** The agent with no parent; `undefined` for a session that has none. */
export function mainAgent(session: Session): Agent | undefined {
  return session.agents.find((agent) => agent.parent_id === null)
}
