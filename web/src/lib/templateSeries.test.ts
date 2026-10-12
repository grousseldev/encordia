import { describe, expect, it } from 'vitest'
import type { TemplateStepStats } from '../bindings/TemplateStepStats'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import { templateWorkflowRow, unitStats } from '../test-data'
import {
  changeMarks,
  costChart,
  DEFAULT_RANGE,
  inRange,
  pointStyle,
  stepSeries,
} from './templateSeries'

/** A started, done step of `usd` dollars. */
function step(id: string, usd: number, overrides: Partial<TemplateStepStats> = {}): TemplateStepStats {
  return {
    id,
    status: 'done',
    stats: unitStats({ cost: { kind: 'recorded', usd, unknown_calls: 0 } }),
    items: null,
    ...overrides,
  }
}

function workflow(id: number, steps: TemplateStepStats[], overrides: Partial<TemplateWorkflowRow> = {}) {
  return templateWorkflowRow({ id, steps, ...overrides })
}

describe('the range', () => {
  const rows = Array.from({ length: 60 }, (_, index) => workflow(index + 1, []))

  it('keeps the last 20 Workflows by default, the last 50 or all of them', () => {
    expect(DEFAULT_RANGE).toBe('20')
    expect(inRange(rows, '20').map((row) => row.id)).toEqual(
      Array.from({ length: 20 }, (_, index) => 41 + index),
    )
    expect(inRange(rows, '50')).toHaveLength(50)
    expect(inRange(rows, '50')[0].id).toBe(11)
    expect(inRange(rows, 'all')).toHaveLength(60)
  })

  it('keeps every Workflow of a series shorter than the range', () => {
    expect(inRange(rows.slice(0, 3), '20').map((row) => row.id)).toEqual([1, 2, 3])
    expect(inRange([], '20')).toEqual([])
  })
})

describe('the series of a step', () => {
  it('is a gap, never a zero, where a Workflow has no such step', () => {
    const rows = [
      workflow(1, [step('plan', 1), step('build', 4)]),
      workflow(2, [step('plan', 2)]),
      workflow(3, [step('plan', 3), step('build', 6)]),
    ]

    expect(stepSeries(rows, 'cost')).toEqual([
      { id: 'plan', values: [1, 2, 3] },
      { id: 'build', values: [4, null, 6] },
    ])
  })

  it('is a gap for a step that has not started or whose figure is unknown', () => {
    const unknown = { kind: 'unknown' as const, usd: null, unknown_calls: 2 }
    const rows = [
      workflow(1, [step('plan', 1)]),
      workflow(2, [step('plan', 0, { status: 'pending', stats: null })]),
      workflow(3, [step('plan', 0, { stats: unitStats({ cost: unknown }) })]),
      workflow(4, [step('plan', 0)]),
    ]

    expect(stepSeries(rows, 'cost')).toEqual([{ id: 'plan', values: [1, null, null, 0] }])
  })

  it('lists steps in the order they first appear, a step added later after the others', () => {
    const rows = [
      workflow(1, [step('plan', 1), step('build', 1)]),
      workflow(2, [step('plan', 1), step('review', 1), step('build', 1)]),
    ]

    expect(stepSeries(rows, 'cost').map((series) => series.id)).toEqual(['plan', 'build', 'review'])
  })

  it('reads the other figures of a step by metric, with the same gaps', () => {
    const stats = unitStats({
      active_ms: 600_000,
      elapsed_ms: 3_600_000,
      peak_context: null,
      cache_hit_rate: 0.5,
      rework_cost: null,
    })
    const rows = [workflow(1, [step('plan', 1, { stats })]), workflow(2, [])]

    const values = (metric: Parameters<typeof stepSeries>[1]) => stepSeries(rows, metric)[0]?.values
    expect(values('active')).toEqual([600_000, null])
    expect(values('waiting')).toEqual([3_000_000, null])
    expect(values('cache_hit')).toEqual([0.5, null])
    expect(values('peak_context')).toEqual([null, null])
    expect(values('rework')).toEqual([null, null])
  })
})

describe('the cost per workflow', () => {
  it('stacks by step, a missing step adding nothing', () => {
    const rows = [
      workflow(1, [step('plan', 1), step('build', 4)], { cost: { kind: 'recorded', usd: 5, unknown_calls: 0 } }),
      workflow(2, [step('plan', 2)], { cost: { kind: 'recorded', usd: 2, unknown_calls: 0 } }),
    ]

    const chart = costChart(rows, 'step')

    expect(chart.series.map((series) => series.key)).toEqual(['plan', 'build'])
    expect(chart.bars.map((bar) => bar.values)).toEqual([
      { plan: 1, build: 4 },
      { plan: 2, build: null },
    ])
    expect(chart.bars.map((bar) => bar.total)).toEqual([5, 2])
  })

  it('stacks by model, the dearest first, and by token kind', () => {
    const rows = [workflow(1, [])]

    const byModel = costChart(rows, 'model')
    const byKind = costChart(rows, 'kind')

    expect(byModel.series.map((series) => series.label)).toEqual([
      'claude-opus-5-5',
      'claude-sonnet-5',
    ])
    expect(byModel.bars[0].values).toEqual({ 'claude-opus-5-5': 0.4, 'claude-sonnet-5': 0.1 })
    expect(byKind.series.map((series) => series.key)).toEqual([
      'input',
      'output',
      'cache_read',
      'cache_write',
      'unsplit',
    ])
    expect(byKind.bars[0].values).toEqual({
      input: 0.1,
      output: 0.25,
      cache_read: 0.05,
      cache_write: 0.1,
      unsplit: 0,
    })
  })

  it('has no total for a Workflow whose cost is unknown, and counts its unknown calls', () => {
    const unknown = { kind: 'unknown' as const, usd: null, unknown_calls: 3 }

    const chart = costChart([workflow(1, [], { cost: unknown })], 'step')

    expect(chart.bars[0].total).toBeNull()
    expect(chart.bars[0].unknownCalls).toBe(3)
  })
})

describe('the template-change marks', () => {
  it('are the Workflows the server flagged, the first of the range included', () => {
    const rows = [
      workflow(7, [], { template_changed: true }),
      workflow(8, []),
      workflow(9, [], { template_changed: true }),
    ]

    expect(changeMarks(rows)).toEqual([7, 9])
    expect(changeMarks([])).toEqual([])
  })
})

describe('the point style by status', () => {
  it('is plain for a done Workflow, red for a failed one and orange for a stopped one', () => {
    expect(pointStyle('done')).toMatchObject({ hollow: false });
    expect(pointStyle('failed')).toEqual({ color: '#dc2626', hollow: false })
    expect(pointStyle('stopped')).toEqual({ color: '#ea580c', hollow: false })
  })

  it('is hollow for a Workflow in progress, running or waiting', () => {
    expect(pointStyle('running').hollow).toBe(true)
    expect(pointStyle('waiting').hollow).toBe(true)
    expect(pointStyle('running').color).toBe(pointStyle('done').color)
  })
})
