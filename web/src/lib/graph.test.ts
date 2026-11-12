import { describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { Step } from '../bindings/Step'
import type { WorkflowItemRow } from '../bindings/WorkflowItemRow'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { templateStep as step, workflowItemRow, workflowStepRow } from '../test-data'
import { sessionToGraph, templateToGraph, workflowToGraph } from './graph'

function agent(overrides: Partial<Agent> & Pick<Agent, 'id'>): Agent {
  return {
    parent_id: null,
    spawned_by_tool_call: null,
    agent_type: null,
    description: null,
    model: null,
    provider: null,
    started_at: null,
    ended_at: null,
    llm_calls: 0,
    usage: { input: 0, output: 0, cache_read: 0, cache_write: 0 },
    recorded_cost: null,
    context: null,
    turn: null,
    calls: [],
    tool_calls: [],
    timeline: [],
    ...overrides,
  }
}

function session(agents: Agent[]): Session {
  return { id: 's1', source: 'oh-my-pi', cwd: '/repo', agents, issues: [] }
}

describe('sessionToGraph', () => {
  it('labels a node with the description, else the agent type, else the shortened id', () => {
    const described = agent({ id: 'a1', description: 'Fix the flaky test', agent_type: 'Explore' })
    const typed = agent({ id: 'a2', parent_id: 'a1', agent_type: 'Explore' })
    const bare = agent({ id: '01a0d900-1a2b-7000-8000-0a0b0c0d0e0f', parent_id: 'a1' })

    const { nodes } = sessionToGraph(session([described, typed, bare]), {}, {})

    const labels = Object.fromEntries(nodes.map((node) => [node.id, node.label]))
    expect(labels.a1).toBe('Fix the flaky test')
    expect(labels.a2).toBe('Explore')
    expect(labels['01a0d900-1a2b-7000-8000-0a0b0c0d0e0f']).toBe('01a0d900')
  })

  it('adds one edge per parent link, nested subagents included, in depth-first order matching the core\'s children_of', () => {
    // Same scenario as `children_of_sorts_newest_first_ties_by_id_and_none_last`
    // (crates/vibetrace-core/src/model.rs): main's children come back
    // newest-started first, no-start siblings last, ties broken by id, and
    // "b"'s own child ("grandchild") never leaks into main's siblings.
    const agents = [
      agent({ id: 'main', started_at: '2026-01-01T00:00:00Z' }),
      agent({ id: 'a', parent_id: 'main', started_at: '2026-01-01T00:01:40Z' }),
      agent({ id: 'no-start-2', parent_id: 'main' }),
      agent({ id: 'no-start-1', parent_id: 'main' }),
      agent({ id: 'tie-2', parent_id: 'main', started_at: '2026-01-01T00:03:20Z' }),
      agent({ id: 'tie-1', parent_id: 'main', started_at: '2026-01-01T00:03:20Z' }),
      agent({ id: 'b', parent_id: 'main', started_at: '2026-01-01T00:05:00Z' }),
      agent({ id: 'grandchild', parent_id: 'b', started_at: '2026-01-01T00:06:40Z' }),
    ]

    const { nodes, edges } = sessionToGraph(session(agents), {}, {})

    expect(nodes.map((node) => node.id)).toEqual([
      'main',
      'b',
      'grandchild',
      'tie-1',
      'tie-2',
      'a',
      'no-start-1',
      'no-start-2',
    ])
    expect(edges).toHaveLength(7)
    expect(edges).toContainEqual({ source: 'main', target: 'b' })
    expect(edges).toContainEqual({ source: 'b', target: 'grandchild' })
  })

  it('keeps an orphan agent as a disconnected node instead of dropping it', () => {
    const main = agent({ id: 'main' })
    const orphan = agent({ id: 'orphan', parent_id: 'ghost-parent' })

    const { nodes, edges } = sessionToGraph(session([main, orphan]), {}, {})

    expect(nodes.map((node) => node.id)).toEqual(['main', 'orphan'])
    expect(edges).toHaveLength(0)
  })

  it('sums the four usage counters into each node\'s total tokens', () => {
    const main = agent({
      id: 'main',
      usage: { input: 100, output: 50, cache_read: 10, cache_write: 5 },
    })

    const { nodes } = sessionToGraph(session([main]), {}, {})

    expect(nodes[0].tokens).toBe('165')
  })

  it('formats each node\'s cost from agent_costs, missing entries counting as unknown', () => {
    const main = agent({ id: 'main' })
    const costs: SessionDetail['agent_costs'] = {
      main: { kind: 'recorded', usd: 1.5, unknown_calls: 0 },
    }

    const { nodes } = sessionToGraph(session([main]), costs, {})

    expect(nodes[0].cost).toBe('$1.5000')

    const { nodes: withoutCost } = sessionToGraph(session([main]), {}, {})
    expect(withoutCost[0].cost).toBe('$?')
  })

  it("shows each node's Active time, not its first-to-last span", () => {
    const woken = agent({
      id: 'woken',
      started_at: '2026-10-01T11:00:00Z',
      ended_at: '2026-10-01T13:00:00Z',
    })
    const stats: SessionDetail['agent_stats'] = {
      woken: {
        by_model: [],
        cost_by_kind: { input: 0, output: 0, cache_read: 0, cache_write: 0, unsplit: 0 },
        cache_hit_rate: null,
        active_ms: 65_000,
        span_ms: 7_200_000,
        peak_context: null,
        compactions: 0,
        compaction_times: [],
        context_points: [],
      },
    }

    const { nodes } = sessionToGraph(session([woken]), {}, stats)

    expect(nodes[0].duration).toBe('1m05s')
  })

  it("falls back to the span for a node whose agent has no stats", () => {
    const old = agent({
      id: 'old',
      started_at: '2026-10-01T11:00:00Z',
      ended_at: '2026-10-01T11:03:07Z',
    })

    const { nodes } = sessionToGraph(session([old]), {}, {})

    expect(nodes[0].duration).toBe('3m07s')
  })
})

describe('templateToGraph', () => {
  it('yields one node per step in template order, even when a step is listed before the ones it needs', () => {
    const { nodes } = templateToGraph([
      step({ id: 'review', needs: ['build'] }),
      step({ id: 'build' }),
      step({ id: 'plan' }),
    ])

    expect(nodes.map((node) => node.id)).toEqual(['review', 'build', 'plan'])
  })

  it('adds one edge per needs entry, from the needed step to the step, in template then needs order', () => {
    const { edges } = templateToGraph([
      step({ id: 'spec' }),
      step({ id: 'branch', needs: ['spec'] }),
      step({ id: 'tickets', needs: ['spec'] }),
      step({ id: 'implement', needs: ['tickets', 'branch'] }),
    ])

    expect(edges).toEqual([
      { source: 'spec', target: 'branch' },
      { source: 'spec', target: 'tickets' },
      { source: 'tickets', target: 'implement' },
      { source: 'branch', target: 'implement' },
    ])
  })

  it('leaves a step with no needs as a root: no edge targets it', () => {
    const { nodes, edges } = templateToGraph([
      step({ id: 'a' }),
      step({ id: 'b' }),
      step({ id: 'c', needs: ['a'] }),
    ])

    expect(nodes).toHaveLength(3)
    expect(edges.filter((edge) => edge.target === 'a' || edge.target === 'b')).toEqual([])
  })

  it('keeps parallel steps, which share the same needs, in template order with their edges in that order too', () => {
    // ELK keeps the model order within a layer: nodes then edges decide the
    // left-to-right order of "tickets" and "branch" under "spec".
    const { nodes, edges } = templateToGraph([
      step({ id: 'spec' }),
      step({ id: 'tickets', needs: ['spec'] }),
      step({ id: 'branch', needs: ['spec'] }),
    ])

    expect(nodes.map((node) => node.id)).toEqual(['spec', 'tickets', 'branch'])
    expect(edges.map((edge) => edge.target)).toEqual(['tickets', 'branch'])
  })

  it('carries what a step node shows: Source, model, effort, skills, badges and the iterated step', () => {
    const { nodes } = templateToGraph([
      step({ id: 'tickets', source: 'claude-code', model: 'claude-opus-5-5' }),
      step({
        id: 'implement',
        source: 'omp',
        model: 'some-new-model',
        effort: 'xhigh',
        skills: ['implement', 'tdd'],
        interactive: true,
        gate: true,
        needs: ['tickets'],
        for_each: 'tickets',
        parallel: true,
      }),
    ])

    expect(nodes[0]).toEqual({
      id: 'tickets',
      source: 'claude-code',
      model: 'claude-opus-5-5',
      effort: 'high',
      skills: [],
      interactive: false,
      gate: false,
      forEach: null,
      parallel: false,
    })
    expect(nodes[1]).toEqual({
      id: 'implement',
      source: 'omp',
      model: 'some-new-model',
      effort: 'xhigh',
      skills: ['implement', 'tdd'],
      interactive: true,
      gate: true,
      forEach: 'tickets',
      parallel: true,
    })
  })
})

function stepRow(
  stepFields: Partial<Step> & Pick<Step, 'id'>,
  status: WorkflowStepRow['status'],
): WorkflowStepRow {
  return workflowStepRow({ step: stepFields, status })
}

describe('workflowToGraph', () => {
  it("puts each step's recorded status on its node, in the frozen template's order", () => {
    const { nodes } = workflowToGraph([
      stepRow({ id: 'spec' }, 'done'),
      stepRow({ id: 'tickets', needs: ['spec'] }, 'running'),
      stepRow({ id: 'branch', needs: ['spec'] }, 'failed'),
      stepRow({ id: 'implement', needs: ['tickets', 'branch'] }, 'pending'),
    ])

    expect(nodes.map((node) => [node.id, node.status])).toEqual([
      ['spec', 'done'],
      ['tickets', 'running'],
      ['branch', 'failed'],
      ['implement', 'pending'],
    ])
  })

  it("draws the template's graph: the same nodes fields and one edge per needs entry", () => {
    const rows = [
      stepRow({ id: 'spec', gate: true }, 'waiting'),
      stepRow({ id: 'build', needs: ['spec'], source: 'claude-code' }, 'pending'),
    ]

    const graph = workflowToGraph(rows)
    const planned = templateToGraph(rows.map((row) => row.step))

    expect(graph.edges).toEqual([{ source: 'spec', target: 'build' }])
    expect(graph.edges).toEqual(planned.edges)
    expect(
      graph.nodes.map(
        ({ status: _status, takenOver: _takenOver, warning: _warning, ...node }) => node,
      ),
    ).toEqual(planned.nodes)
  })

  it('marks the nodes of the steps that were taken over', () => {
    const { nodes } = workflowToGraph([
      { ...stepRow({ id: 'spec' }, 'waiting'), taken_over_at: '2026-01-01T10:00:00Z' },
      stepRow({ id: 'build', needs: ['spec'] }, 'pending'),
    ])

    expect(nodes.map((node) => [node.id, node.takenOver])).toEqual([
      ['spec', true],
      ['build', false],
    ])
  })

  it('puts the Step warning of each step on its node', () => {
    const { nodes } = workflowToGraph([
      { ...stepRow({ id: 'spec' }, 'done'), warning: 'ran with the default' },
      stepRow({ id: 'build', needs: ['spec'] }, 'pending'),
    ])

    expect(nodes.map((node) => [node.id, node.warning])).toEqual([
      ['spec', 'ran with the default'],
      ['build', null],
    ])
  })

  it('leaves a template graph node without a status', () => {
    const { nodes } = templateToGraph([step({ id: 'spec' })])

    expect(nodes[0].status).toBeUndefined()
  })
})

describe('workflowToGraph, a repeated step', () => {
  const tickets = (): WorkflowStepRow => stepRow({ id: 'tickets' }, 'done')
  const review = (): WorkflowStepRow => stepRow({ id: 'review', needs: ['implement'] }, 'pending')
  const implement = (items: WorkflowItemRow[] | null): WorkflowStepRow => ({
    ...stepRow(
      { id: 'implement', needs: ['tickets'], for_each: 'tickets', interactive: true, gate: true },
      'running',
    ),
    items,
  })

  it('stays one node with its for_each badge data until its items are known', () => {
    const { nodes, edges } = workflowToGraph([tickets(), implement(null), review()])

    expect(nodes.map((node) => node.id)).toEqual(['tickets', 'implement', 'review'])
    expect(nodes[1].forEach).toBe('tickets')
    expect(nodes[1].label).toBeUndefined()
    expect(edges).toEqual([
      { source: 'tickets', target: 'implement' },
      { source: 'implement', target: 'review' },
    ])
  })

  it('is replaced by one node per item, in run order, labelled "<step> · <item>" with the item status', () => {
    const { nodes } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 't1', status: 'done' }),
        workflowItemRow({ id: 't2', status: 'waiting', taken_over_at: '2026-01-01T10:00:00Z' }),
        workflowItemRow({ id: 't3' }),
      ]),
      review(),
    ])

    expect(nodes.map((node) => node.id)).toEqual([
      'tickets',
      'implement/t1',
      'implement/t2',
      'implement/t3',
      'review',
    ])
    expect(nodes.slice(1, 4).map((node) => [node.label, node.status, node.takenOver])).toEqual([
      ['implement · t1', 'done', false],
      ['implement · t2', 'waiting', true],
      ['implement · t3', 'pending', false],
    ])
    expect(nodes[1]).toMatchObject({
      stepId: 'implement',
      itemId: 't1',
      interactive: true,
      gate: true,
      forEach: null,
    })
    expect(nodes[0].label).toBeUndefined()
  })

  it("puts each item's own Step warning on its node, whatever its step's", () => {
    const { nodes } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 't1', warning: 'ran with the default' }),
        workflowItemRow({ id: 't2' }),
      ]),
      review(),
    ])

    expect(nodes.slice(1, 3).map((node) => [node.id, node.warning])).toEqual([
      ['implement/t1', 'ran with the default'],
      ['implement/t2', null],
    ])
  })

  it('keeps the parallel badge data of a parallel step on each of its item nodes and on the unexpanded node', () => {
    const parallelImplement = (items: WorkflowItemRow[] | null): WorkflowStepRow => ({
      ...stepRow(
        { id: 'implement', needs: ['tickets'], for_each: 'tickets', parallel: true },
        'running',
      ),
      items,
    })

    const planned = workflowToGraph([tickets(), parallelImplement(null)])
    const expanded = workflowToGraph([
      tickets(),
      parallelImplement([workflowItemRow({ id: 't1' }), workflowItemRow({ id: 't2' })]),
    ])

    expect(planned.nodes.map((node) => node.parallel)).toEqual([false, true])
    expect(expanded.nodes.map((node) => node.parallel)).toEqual([false, true, true])
  })

  it("gives each item node its item's merge, none to the other nodes", () => {
    const merged = { state: 'merged', commit: 'abcdef1234567890' } as const
    const { nodes } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 't1', status: 'done', merge: merged }),
        workflowItemRow({ id: 't2', status: 'done', merge: { state: 'nothing' } }),
        workflowItemRow({ id: 't3' }),
      ]),
      review(),
    ])

    expect(nodes.map((node) => node.merge ?? null)).toEqual([
      null,
      merged,
      { state: 'nothing' },
      null,
      null,
    ])
  })

  it("gives each item node its item's Conflict resolution state, none to the other nodes", () => {
    const conflict = (state: 'running' | 'resolved') => ({ state, commit: 'abcdef1', files: ['a'] })
    const { nodes } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 't1', conflict_resolution: conflict('running') }),
        workflowItemRow({ id: 't2', conflict_resolution: conflict('resolved') }),
        workflowItemRow({ id: 't3' }),
      ]),
      review(),
    ])

    expect(nodes.map((node) => node.conflict ?? null)).toEqual([null, 'running', 'resolved', null, null])
  })

  it('links every edge into the step to each item without needs and every edge out of it from each item no other item needs', () => {
    const { edges } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 'a' }),
        workflowItemRow({ id: 'b' }),
        workflowItemRow({ id: 'c', needs: ['a', 'b'] }),
        workflowItemRow({ id: 'd', needs: ['a'] }),
      ]),
      review(),
    ])

    expect(edges).toEqual([
      { source: 'tickets', target: 'implement/a' },
      { source: 'tickets', target: 'implement/b' },
      { source: 'implement/c', target: 'review' },
      { source: 'implement/d', target: 'review' },
      { source: 'implement/a', target: 'implement/c' },
      { source: 'implement/b', target: 'implement/c' },
      { source: 'implement/a', target: 'implement/d' },
    ])
  })

  it('chains one item after another through their needs, one line of nodes for a plain list', () => {
    const { edges } = workflowToGraph([
      tickets(),
      implement([
        workflowItemRow({ id: 't1' }),
        workflowItemRow({ id: 't2', needs: ['t1'] }),
      ]),
      review(),
    ])

    expect(edges).toEqual([
      { source: 'tickets', target: 'implement/t1' },
      { source: 'implement/t2', target: 'review' },
      { source: 'implement/t1', target: 'implement/t2' },
    ])
  })

  it('links two repeated steps item to item through their boundary items', () => {
    const second: WorkflowStepRow = {
      ...stepRow({ id: 'verify', needs: ['implement'], for_each: 'tickets' }, 'pending'),
      items: [workflowItemRow({ id: 'v1' })],
    }
    const { edges } = workflowToGraph([
      tickets(),
      implement([workflowItemRow({ id: 't1' }), workflowItemRow({ id: 't2' })]),
      second,
    ])

    expect(edges).toContainEqual({ source: 'implement/t1', target: 'verify/v1' })
    expect(edges).toContainEqual({ source: 'implement/t2', target: 'verify/v1' })
  })
})
