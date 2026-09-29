// The Agent graph, pure (spec #46): from a session detail to an ordered
// list of nodes and edges React Flow (through `layout.ts`) can lay out and
// render, with no dependency on the DOM or on ELK.

import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { SessionDetail } from '../bindings/SessionDetail'
import { agentLabel, formatCost, formatDuration, formatTokens } from './format'

export interface GraphNode {
  id: string
  label: string
  model: string
  cost: string
  duration: string
  tokens: string
}

export interface GraphEdge {
  source: string
  target: string
}

export interface GraphModel {
  nodes: GraphNode[]
  edges: GraphEdge[]
}

/**
 * One node per agent (id, label, model, formatted cost, duration, total
 * tokens = sum of the four usage counters) and one edge per parent link
 * (parent -> subagent, no label).
 *
 * Node order is depth-first from the main agent (the agent with no
 * `parent_id`), parent before its subagents, siblings ordered like the
 * core's `children_of` (most recently started first; no start last; ties
 * broken by agent id ascending; see CONTEXT.md, "Sibling subagents").
 *
 * An agent whose `parent_id` matches no agent in the session (including
 * the main agent's own `null` parent, which is never given an edge) stays
 * a disconnected node instead of disappearing. Agents unreachable from the
 * main agent are appended last, each still walked depth-first through its
 * own reachable subagents.
 */
export function sessionToGraph(
  session: Session,
  agentCosts: SessionDetail['agent_costs'],
): GraphModel {
  const byId = new Map(session.agents.map((agent) => [agent.id, agent]))
  const childrenByParent = new Map<string, Agent[]>()
  for (const agent of session.agents) {
    if (agent.parent_id !== null && byId.has(agent.parent_id)) {
      const siblings = childrenByParent.get(agent.parent_id) ?? []
      siblings.push(agent)
      childrenByParent.set(agent.parent_id, siblings)
    }
  }
  for (const siblings of childrenByParent.values()) {
    siblings.sort(
      (a, b) =>
        compareStartedDesc(a.started_at, b.started_at) ||
        (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
    )
  }

  const nodes: GraphNode[] = []
  const edges: GraphEdge[] = []
  const visited = new Set<string>()

  function visit(agent: Agent): void {
    if (visited.has(agent.id)) return
    visited.add(agent.id)
    nodes.push(toGraphNode(agent, agentCosts))
    for (const child of childrenByParent.get(agent.id) ?? []) {
      edges.push({ source: agent.id, target: child.id })
      visit(child)
    }
  }

  const mainAgent = session.agents.find((agent) => agent.parent_id === null)
  if (mainAgent) visit(mainAgent)
  // Every agent not reached from the main agent (an orphan, or the root of
  // another disconnected component) is walked in the session's own order,
  // `visit`'s guard skipping whatever the traversal above already covered.
  for (const agent of session.agents) visit(agent)

  return { nodes, edges }
}

function toGraphNode(agent: Agent, agentCosts: SessionDetail['agent_costs']): GraphNode {
  const totalTokens =
    agent.usage.input + agent.usage.output + agent.usage.cache_read + agent.usage.cache_write
  return {
    id: agent.id,
    label: agentLabel(agent),
    model: agent.model ?? '?',
    cost: formatCost(agentCosts[agent.id]),
    duration: formatDuration(agent.started_at, agent.ended_at),
    tokens: formatTokens(totalTokens),
  }
}

/** Newest-`started_at`-first comparator, `null` last, shared with
 * `timeline.ts`'s `spawnedSubagents` so both agree on sibling order
 * (CONTEXT.md, "Sibling subagents"). */
export function compareStartedDesc(a: string | null, b: string | null): number {
  if (a === b) return 0
  if (a === null) return 1
  if (b === null) return -1
  const ta = new Date(a).getTime()
  const tb = new Date(b).getTime()
  if (ta === tb) return 0
  return ta > tb ? -1 : 1
}

