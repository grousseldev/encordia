// What a session used, summed over its agents (main agent and subagents):
// the figures the Terminal control screen's "Usage" section shows, and the
// session's time range the session summary shares.

import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { Usage } from '../bindings/Usage'

export interface SessionUsage {
  startedAt: string | null
  endedAt: string | null
  /** The four token counters, each summed over every agent. */
  usage: Usage
  llmCalls: number
  agents: number
}

/** Earliest agent start / latest agent end, the same definition as the
 * session list row (`crates/vibetrace/src/archive.rs`'s `SessionSummary`,
 * spec #39). */
export function sessionTimeRange(agents: Agent[]): {
  startedAt: string | null
  endedAt: string | null
} {
  let startedAt: string | null = null
  let startedAtMs = Infinity
  let endedAt: string | null = null
  let endedAtMs = -Infinity
  for (const agent of agents) {
    if (agent.started_at) {
      const ms = new Date(agent.started_at).getTime()
      if (ms < startedAtMs) {
        startedAtMs = ms
        startedAt = agent.started_at
      }
    }
    if (agent.ended_at) {
      const ms = new Date(agent.ended_at).getTime()
      if (ms > endedAtMs) {
        endedAtMs = ms
        endedAt = agent.ended_at
      }
    }
  }
  return { startedAt, endedAt }
}

export function sessionUsage(session: Session): SessionUsage {
  const usage: Usage = { input: 0, output: 0, cache_read: 0, cache_write: 0 }
  let llmCalls = 0
  for (const agent of session.agents) {
    usage.input += agent.usage.input
    usage.output += agent.usage.output
    usage.cache_read += agent.usage.cache_read
    usage.cache_write += agent.usage.cache_write
    llmCalls += agent.llm_calls
  }
  return { ...sessionTimeRange(session.agents), usage, llmCalls, agents: session.agents.length }
}
