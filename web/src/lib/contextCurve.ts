// The data of the context curve of a step's Usage tab (milestone 7c, spec
// #214): what an agent's `AgentStats` says, shaped for the chart.

import type { AgentStats } from '../bindings/AgentStats'
import type { Session } from '../bindings/Session'
import { agentLabel } from './format'
import { mainAgent } from './mainAgent'

export interface CurvePoint {
  /** The call's date, in milliseconds since the epoch. */
  at: number
  /** The call's Context size. */
  tokens: number
  /** The model's Context window at that date; `null` when unknown, a gap in
   * the window line. */
  window: number | null
}

export interface ContextCurve {
  /** One point per LLM call with a non-zero Context size, in time order. */
  points: CurvePoint[]
  /** The date of each dated compaction, in time order. */
  marks: number[]
}

/** The curve of an agent; empty without stats for it. */
export function contextCurve(stats: AgentStats | undefined): ContextCurve {
  if (stats === undefined) return { points: [], marks: [] }
  const points = stats.context_points
    .map((point) => ({ at: Date.parse(point.at), tokens: point.tokens, window: point.window }))
    .sort((a, b) => a.at - b.at)
  const marks = stats.compaction_times.map((at) => Date.parse(at)).sort((a, b) => a - b)
  return { points, marks }
}

export interface CurveAgent {
  id: string
  label: string
}

/** The agents the curve can show: the main agent, which it shows by default,
 * then the subagents. */
export function curveAgents(session: Session): CurveAgent[] {
  const main = mainAgent(session)
  const subagents = session.agents.filter((agent) => agent !== main)
  return [
    ...(main === undefined ? [] : [{ id: main.id, label: 'Main agent' }]),
    ...subagents.map((agent) => ({ id: agent.id, label: agentLabel(agent) })),
  ]
}
