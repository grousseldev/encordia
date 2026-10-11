import { describe, expect, it } from 'vitest'
import type { AgentStats } from '../bindings/AgentStats'
import { sessionDetail } from '../test-data'
import { contextCurve, curveAgents } from './contextCurve'

function agentStats(overrides: Partial<AgentStats> = {}): AgentStats {
  return {
    by_model: [],
    cost_by_kind: { input: 0, output: 0, cache_read: 0, cache_write: 0, unsplit: 0 },
    cache_hit_rate: null,
    active_ms: 0,
    span_ms: null,
    peak_context: null,
    compactions: 0,
    compaction_times: [],
    context_points: [],
    ...overrides,
  }
}

describe('contextCurve', () => {
  it('has one point per call, in time order, with the window at its date', () => {
    const curve = contextCurve(
      agentStats({
        context_points: [
          { at: '2026-10-01T10:05:00Z', tokens: 9_000, window: 1_000_000 },
          { at: '2026-10-01T10:00:00Z', tokens: 150_000, window: 200_000 },
        ],
      }),
    )

    expect(curve.points).toEqual([
      { at: Date.parse('2026-10-01T10:00:00Z'), tokens: 150_000, window: 200_000 },
      { at: Date.parse('2026-10-01T10:05:00Z'), tokens: 9_000, window: 1_000_000 },
    ])
  })

  it('keeps a call whose model has no window, as a gap in the window line', () => {
    const curve = contextCurve(
      agentStats({ context_points: [{ at: '2026-10-01T10:00:00Z', tokens: 5, window: null }] }),
    )

    expect(curve.points[0].window).toBeNull()
  })

  it('marks each compaction at its date', () => {
    const curve = contextCurve(
      agentStats({ compactions: 2, compaction_times: ['2026-10-01T10:03:00Z', '2026-10-01T10:01:00Z'] }),
    )

    expect(curve.marks).toEqual([Date.parse('2026-10-01T10:01:00Z'), Date.parse('2026-10-01T10:03:00Z')])
  })

  it('is empty for an agent the session detail has no stats for', () => {
    expect(contextCurve(undefined)).toEqual({ points: [], marks: [] })
  })
})

describe('curveAgents', () => {
  it('lists the main agent first, then the subagents, by label', () => {
    const detail = sessionDetail()
    const main = detail.session.agents[0]
    detail.session.agents = [
      { ...main, id: 'main', parent_id: null },
      { ...main, id: 'sub-1', parent_id: 'main', description: 'Explore the parser' },
      { ...main, id: 'sub-2', parent_id: 'main', description: null, agent_type: 'Explore' },
    ]

    expect(curveAgents(detail.session)).toEqual([
      { id: 'main', label: 'Main agent' },
      { id: 'sub-1', label: 'Explore the parser' },
      { id: 'sub-2', label: 'Explore' },
    ])
  })
})
