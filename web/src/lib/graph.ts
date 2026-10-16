// The Agent graph, pure (spec #46): from a session detail to an ordered
// list of nodes and edges React Flow (through `layout.ts`) can lay out and
// render, with no dependency on the DOM or on ELK.

import type { Agent } from '../bindings/Agent'
import type { ConflictResolutionState } from '../bindings/ConflictResolutionState'
import type { Session } from '../bindings/Session'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { Step } from '../bindings/Step'
import type { StepStatus } from '../bindings/StepStatus'
import type { WorkflowItemMerge } from '../bindings/WorkflowItemMerge'
import type { WorkflowItemRow } from '../bindings/WorkflowItemRow'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import {
  agentLabel,
  formatCost,
  formatDuration,
  formatDurationMs,
  formatTokens,
  unknownCallsTitle,
} from './format'
import { mainAgent } from './mainAgent'

export interface GraphNode {
  id: string
  label: string
  model: string
  cost: string
  /** The tooltip of the cost's `+?` mark; `undefined` without a mark. */
  costTitle: string | undefined
  duration: string
  tokens: string
}

export interface GraphEdge {
  source: string
  target: string
}

/** Nodes of type `N` (agents by default) and the edges between them: what
 * `layout.ts` lays out, for any node type that carries an `id`. */
export interface GraphModel<N extends { id: string } = GraphNode> {
  nodes: N[]
  edges: GraphEdge[]
}

/** What a step node shows (milestone 5, spec #87): `forEach` names the
 * step a `for_each` step iterates over, `null` for any other step, and
 * `parallel` whether its items run at the same time (spec #138): an item
 * node keeps its step's `parallel`.
 * `status` is what a Workflow's run recorded for the step (milestone 6,
 * spec #97) and `takenOver` whether the user took the step over (spec
 * #109): both absent on the planned template's graph. An item node of a
 * repeated step (spec #123) has `label` ("<step> · <item>"), `stepId` and
 * `itemId`, and no `forEach`: it is the step's run, not its plan; `merge`
 * says how its item was merged (spec #138), `null` until then; `warning` is
 * the Step warning of its step or item (spec #270), `null` when it has none,
 * absent on the planned template's graph. */
export interface StepGraphNode {
  id: string
  source: Step['source']
  model: string
  effort: Step['effort']
  skills: string[]
  interactive: boolean
  gate: boolean
  forEach: string | null
  parallel: boolean
  status?: StepStatus
  takenOver?: boolean
  merge?: WorkflowItemMerge | null
  conflict?: ConflictResolutionState | null
  warning?: string | null
  label?: string
  stepId?: string
  itemId?: string
}

/**
 * The planned workflow's graph: one node per step, in template order (ELK
 * keeps it within a layer, so it is also the left-to-right order on
 * screen), and one edge per `needs` entry, from the needed step to the
 * step, in template then `needs` order. A step with no `needs` is a root.
 * Steps are already validated, so every `needs` names a step.
 */
export function templateToGraph(steps: Step[]): GraphModel<StepGraphNode> {
  return {
    nodes: steps.map((step) => ({
      id: step.id,
      source: step.source,
      model: step.model,
      effort: step.effort,
      skills: step.skills,
      interactive: step.interactive,
      gate: step.gate,
      forEach: step.for_each,
      parallel: step.parallel,
    })),
    edges: steps.flatMap((step) => step.needs.map((needed) => ({ source: needed, target: step.id }))),
  }
}

/** The id of the node of an item of a repeated step: a step id never
 * holds a `/`, so it cannot be a step's. */
export function itemNodeId(stepId: string, itemId: string): string {
  return `${stepId}/${itemId}`
}

/**
 * A Workflow's graph: the frozen template's (`templateToGraph`, steps in
 * template order), each node carrying its step's recorded status. A
 * repeated step whose items are frozen (spec #123) is replaced by one node
 * per item, in run order, labelled "<step> · <item>" with the item's
 * status: every edge into the step goes to each item without `needs`,
 * every edge out of it leaves each item no other item needs, and the items'
 * `needs` are edges between them. Until then it is one node, as planned.
 */
export function workflowToGraph(rows: WorkflowStepRow[]): GraphModel<StepGraphNode> {
  const planned = templateToGraph(rows.map((row) => row.step))
  const itemsOf = new Map<string, WorkflowItemRow[]>()
  for (const row of rows) {
    if (row.items !== null && row.items.length > 0) itemsOf.set(row.step.id, row.items)
  }

  // The nodes an edge into the step reaches, and the ones an edge out of it
  // leaves: the step itself unless it is expanded into its items.
  function entries(stepId: string): string[] {
    const items = itemsOf.get(stepId)
    if (items === undefined) return [stepId]
    return items.filter((item) => item.needs.length === 0).map((item) => itemNodeId(stepId, item.id))
  }
  function exits(stepId: string): string[] {
    const items = itemsOf.get(stepId)
    if (items === undefined) return [stepId]
    return items
      .filter((item) => !items.some((other) => other.needs.includes(item.id)))
      .map((item) => itemNodeId(stepId, item.id))
  }

  const nodes: StepGraphNode[] = planned.nodes.flatMap((node, index) => {
    const row = rows[index]
    const items = itemsOf.get(node.id)
    if (items === undefined) {
      return [
        { ...node, status: row.status, takenOver: row.taken_over_at !== null, warning: row.warning },
      ]
    }
    return items.map((item) => ({
      ...node,
      id: itemNodeId(node.id, item.id),
      label: `${node.id} · ${item.id}`,
      stepId: node.id,
      itemId: item.id,
      forEach: null,
      status: item.status,
      takenOver: item.taken_over_at !== null,
      merge: item.merge,
      conflict: item.conflict_resolution?.state ?? null,
      warning: item.warning,
    }))
  })

  const edges: GraphEdge[] = planned.edges.flatMap((edge) =>
    exits(edge.source).flatMap((source) =>
      entries(edge.target).map((target) => ({ source, target })),
    ),
  )
  for (const [stepId, items] of itemsOf) {
    for (const item of items) {
      for (const needed of item.needs) {
        edges.push({ source: itemNodeId(stepId, needed), target: itemNodeId(stepId, item.id) })
      }
    }
  }
  return { nodes, edges }
}

/** `SessionDetail.agent_stats`, an agent possibly missing from it. */
type AgentStatsById = Partial<SessionDetail['agent_stats']>

/**
 * One node per agent (id, label, model, formatted cost, duration = its
 * Active time (its span when `agentStats` has no entry for it), total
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
  agentStats: AgentStatsById,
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
    nodes.push(toGraphNode(agent, agentCosts, agentStats))
    for (const child of childrenByParent.get(agent.id) ?? []) {
      edges.push({ source: agent.id, target: child.id })
      visit(child)
    }
  }

  const main = mainAgent(session)
  if (main) visit(main)
  // Every agent not reached from the main agent (an orphan, or the root of
  // another disconnected component) is walked in the session's own order,
  // `visit`'s guard skipping whatever the traversal above already covered.
  for (const agent of session.agents) visit(agent)

  return { nodes, edges }
}

function toGraphNode(
  agent: Agent,
  agentCosts: SessionDetail['agent_costs'],
  agentStats: AgentStatsById,
): GraphNode {
  const totalTokens =
    agent.usage.input + agent.usage.output + agent.usage.cache_read + agent.usage.cache_write
  const stats = agentStats[agent.id]
  return {
    id: agent.id,
    label: agentLabel(agent),
    model: agent.model ?? '?',
    cost: formatCost(agentCosts[agent.id]),
    costTitle: unknownCallsTitle(agentCosts[agent.id]),
    // The Active time (ADR 0019); the span only for an agent the server
    // gave no stats.
    duration: stats
      ? formatDurationMs(stats.active_ms)
      : formatDuration(agent.started_at, agent.ended_at),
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

