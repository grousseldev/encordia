import { describe, expect, it } from 'vitest'
import type { TemplateStepStats } from '../bindings/TemplateStepStats'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import { templateWorkflowRow, unitStats } from '../test-data'
import {
  changeMarks,
  costChart,
  DEFAULT_RANGE,
  stepFigureText,
  inRange,
  pointStyle,
  stepRows,
  stepSeries,
  stepScaleText,
  timeChart,
} from './templateSeries'

/** A started, done step of `usd` dollars. */
function step(
  id: string,
  usd: number,
  overrides: Partial<TemplateStepStats> = {},
): TemplateStepStats {
  return {
    id,
    status: 'done',
    stats: unitStats({ cost: { kind: 'recorded', usd, unknown_calls: 0 } }),
    items: null,
    ...overrides,
  }
}

function workflow(
  id: number,
  steps: TemplateStepStats[],
  overrides: Partial<TemplateWorkflowRow> = {},
) {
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

describe('the rows of the per-step view', () => {
  const cost = (usd: number) => step('plan', usd)

  it('puts each point on its own row scale, its min at the bottom and its max at the top', () => {
    const rows = [workflow(1, [cost(2)]), workflow(2, [cost(4)]), workflow(3, [cost(6)])]

    expect(stepRows(rows, 'cost')).toMatchObject([
      { id: 'plan', min: 2, max: 6, positions: [0, 0.5, 1] },
    ])
  })

  it('scales every step on its own, whatever the size of the others', () => {
    const rows = [
      workflow(1, [cost(1), step('build', 100)]),
      workflow(2, [cost(3), step('build', 300)]),
    ]

    const [plan, build] = stepRows(rows, 'cost')
    expect(plan).toMatchObject({ min: 1, max: 3, positions: [0, 1] })
    expect(build).toMatchObject({ min: 100, max: 300, positions: [0, 1] })
  })

  it('draws a flat row, one value or all equal, at mid-height', () => {
    const equal = [workflow(1, [cost(3)]), workflow(2, [cost(3)])]
    expect(stepRows(equal, 'cost')[0]).toMatchObject({ min: 3, max: 3, positions: [0.5, 0.5] })

    const single = [workflow(1, [cost(3)])]
    expect(stepRows(single, 'cost')[0]).toMatchObject({ positions: [0.5] })
  })

  it('leaves a gap, never a zero, for a step a Workflow lacks, outside the scale', () => {
    const rows = [workflow(1, [cost(2)]), workflow(2, []), workflow(3, [cost(6)])]

    expect(stepRows(rows, 'cost')[0]).toMatchObject({
      values: [2, null, 6],
      min: 2,
      max: 6,
      positions: [0, null, 1],
    })
  })

  it('has no scale for a row with no known figure', () => {
    const rows = [workflow(1, [step('plan', 1, { stats: null })])]

    expect(stepRows(rows, 'cost')[0]).toMatchObject({
      values: [null],
      min: null,
      max: null,
      positions: [null],
    })
  })

  it('follows the selected metric', () => {
    const rows = [
      workflow(1, [step('plan', 1, { stats: unitStats({ active_ms: 1_000, cache_hit_rate: 0.2 }) })]),
      workflow(2, [step('plan', 9, { stats: unitStats({ active_ms: 3_000, cache_hit_rate: 0.8 }) })]),
    ]

    expect(stepRows(rows, 'active')[0]).toMatchObject({ values: [1_000, 3_000], min: 1_000, max: 3_000 })
    expect(stepRows(rows, 'cache_hit')[0]).toMatchObject({ values: [0.2, 0.8], min: 0.2, max: 0.8 })
  })

  it('adds the counters of a step over the Workflows given, whatever the metric', () => {
    const counted = (failures: number, retries: number, takeovers: number, refusals: number | null) =>
      step('plan', 1, {
        stats: unitStats({ failures, retries, takeovers, gate_refusals: refusals }),
      })
    const rows = [
      workflow(1, [counted(1, 2, 0, 1)]),
      workflow(2, [counted(0, 1, 1, 2)]),
      workflow(3, []),
      workflow(4, [step('plan', 1, { stats: null })]),
    ]

    for (const metric of ['cost', 'peak_context'] as const) {
      expect(stepRows(rows, metric)[0]?.counters).toEqual({
        failures: 1,
        retries: 3,
        takeovers: 1,
        gateRefusals: 3,
        conflictResolutions: 0,
      })
    }
  })

  it('has no gate-refusal count when no Workflow recorded one, and counts the recorded ones otherwise', () => {
    const refusals = (value: number | null) =>
      step('plan', 1, { stats: unitStats({ gate_refusals: value }) })

    const none = [workflow(1, [refusals(null)]), workflow(2, [refusals(null)])]
    expect(stepRows(none, 'cost')[0]?.counters.gateRefusals).toBeNull()

    const some = [workflow(1, [refusals(null)]), workflow(2, [refusals(2)])]
    expect(stepRows(some, 'cost')[0]?.counters.gateRefusals).toBe(2)
  })

  it('adds the Conflict resolutions of a step over the Workflows in range, ignoring a Workflow without the step', () => {
    const resolved = (count: number) => step('plan', 1, { stats: unitStats({ conflict_resolutions: count }) })
    const rows = [
      workflow(1, [resolved(5)]),
      workflow(2, [resolved(2)]),
      workflow(3, []),
      workflow(4, [resolved(1)]),
      workflow(5, [step('plan', 1, { stats: null })]),
    ]

    expect(stepRows(rows, 'cost')[0]?.counters.conflictResolutions).toBe(8)
    expect(stepRows(rows.slice(1), 'cost')[0]?.counters.conflictResolutions).toBe(3)

    const series = Array.from({ length: 21 }, (_, index) => workflow(index + 1, [resolved(index === 0 ? 100 : 1)]))
    expect(stepRows(series, 'cost')[0]?.counters.conflictResolutions).toBe(120)
    expect(stepRows(inRange(series, '20'), 'cost')[0]?.counters.conflictResolutions).toBe(20)
  })

  it('counts no Conflict resolution as 0, never as not recorded', () => {
    const rows = [workflow(1, [step('plan', 1, { stats: unitStats() })])]

    expect(stepRows(rows, 'cost')[0]?.counters.conflictResolutions).toBe(0)
  })
})

describe('the text of a step figure', () => {
  it('writes a cost in its kind with its mark, the other metrics in their unit', () => {
    const estimated = step('plan', 0, {
      stats: unitStats({
        cost: { kind: 'estimated', usd: 0.5, unknown_calls: 2 },
        rework_cost: { kind: 'recorded', usd: 0.25, unknown_calls: 0 },
        active_ms: 185_000,
        elapsed_ms: 3_785_000,
        peak_context: 12_300,
        cache_hit_rate: 0.75,
      }),
    })
    const rows = [workflow(1, [estimated])]
    const text = (metric: Parameters<typeof stepRows>[1]) =>
      stepFigureText(metric, stepRows(rows, metric)[0], 0)

    expect(text('cost')).toBe('~$0.5000 +?')
    expect(text('rework')).toBe('$0.2500')
    expect(text('active')).toBe('3m05s')
    expect(text('waiting')).toBe('1h00m')
    expect(text('peak_context')).toBe('12.3k')
    expect(text('cache_hit')).toBe('75.0%')
  })

  it('writes a gap as a dash', () => {
    const row = stepRows([workflow(1, [step('plan', 1)]), workflow(2, [])], 'cost')[0]

    expect(stepFigureText('cost', row, 1)).toBe('—')
  })

  it('writes the scale of a row from the figures of its min and max Workflows', () => {
    const estimated = step('plan', 0, {
      stats: unitStats({ cost: { kind: 'estimated', usd: 4, unknown_calls: 1 } }),
    })
    const rows = [workflow(1, [step('plan', 2)]), workflow(2, [estimated])]

    expect(stepScaleText('cost', stepRows(rows, 'cost')[0])).toBe('$2.0000 – ~$4.0000 +?')
    expect(stepScaleText('cost', stepRows(rows.slice(0, 1), 'cost')[0])).toBe('$2.0000')
    const unknown = [workflow(1, [step('plan', 1, { stats: null })])]
    expect(stepScaleText('cost', stepRows(unknown, 'cost')[0])).toBe('—')
  })
})

describe('the cost per workflow', () => {
  it('stacks by step, a missing step adding nothing', () => {
    const rows = [
      workflow(1, [step('plan', 1), step('build', 4)], {
        cost: { kind: 'recorded', usd: 5, unknown_calls: 0 },
      }),
      workflow(2, [step('plan', 2)], {
        cost: { kind: 'recorded', usd: 2, unknown_calls: 0 },
      }),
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
    expect(byModel.bars[0].values).toEqual({
      'claude-opus-5-5': 0.4,
      'claude-sonnet-5': 0.1,
    })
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
    expect(chart.bars[0].cost.unknown_calls).toBe(3)
  })
})

describe('the time per workflow', () => {
  const MIN = 60_000
  const waiting = {
    gate_ms: 0,
    user_ms: 0,
    queue_ms: 0,
    stopped_ms: 0,
    other_ms: 0,
    not_recorded_ms: 0,
  }

  it('shows the Active time and the Waiting time, elapsed minus active, of each Workflow', () => {
    const rows = [
      workflow(1, [], { elapsed_ms: 60 * MIN, active_ms: 20 * MIN }),
      workflow(2, [], { elapsed_ms: 30 * MIN, active_ms: 30 * MIN }),
    ]

    const chart = timeChart(rows, 'total')

    expect(chart.series.map((series) => series.label)).toEqual(['Active', 'Waiting'])
    expect(chart.bars.map((bar) => bar.values)).toEqual([
      { active: 20 * MIN, waiting: 40 * MIN },
      { active: 30 * MIN, waiting: 0 },
    ])
    expect(chart.bars.map((bar) => bar.total)).toEqual([60 * MIN, 30 * MIN])
  })

  it('breaks the Waiting time down by cause, leaving out the causes no Workflow has', () => {
    const rows = [
      workflow(1, [], {
        elapsed_ms: 60 * MIN,
        active_ms: 20 * MIN,
        waiting: { ...waiting, gate_ms: 25 * MIN, user_ms: 15 * MIN },
      }),
      workflow(2, [], {
        elapsed_ms: 40 * MIN,
        active_ms: 10 * MIN,
        waiting: { ...waiting, queue_ms: 5 * MIN, other_ms: 25 * MIN },
      }),
    ]

    const chart = timeChart(rows, 'cause')

    expect(chart.series.map((series) => series.label)).toEqual([
      'Active',
      'Gate',
      'User',
      'Queue',
      'Other',
    ])
    expect(chart.bars[0].values).toEqual({
      active: 20 * MIN,
      gate: 25 * MIN,
      user: 15 * MIN,
      queue: 0,
      other: 0,
    })
    expect(chart.bars[1].values).toEqual({
      active: 10 * MIN,
      gate: 0,
      user: 0,
      queue: 5 * MIN,
      other: 25 * MIN,
    })
  })

  it('shows the waiting of a Workflow from before 7b as not recorded', () => {
    const old = workflow(1, [], {
      elapsed_ms: 60 * MIN,
      active_ms: 20 * MIN,
      waiting: { ...waiting, not_recorded_ms: 40 * MIN },
    })

    const chart = timeChart([old], 'cause')

    expect(chart.series.map((series) => series.label)).toEqual(['Active', 'Not recorded'])
    expect(chart.bars[0].values).toEqual({
      active: 20 * MIN,
      not_recorded: 40 * MIN,
    })
  })

  it('carries what the point and the tooltip need', () => {
    const row = workflow(7, [], {
      name: 'Night run',
      status: 'failed',
      template_changed: true,
    })

    const [bar] = timeChart([row], 'total').bars

    expect(bar).toMatchObject({
      id: 7,
      name: 'Night run',
      status: 'failed',
      templateChanged: true,
      startedAt: row.started_at,
      endedAt: row.ended_at,
    })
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
  it('takes the colour of the status tone, as a CSS variable', () => {
    expect(pointStyle('done').color).toBe('var(--color-success)')
    expect(pointStyle('failed').color).toBe('var(--color-error)')
    expect(pointStyle('running').color).toBe('var(--color-info)')
    expect(pointStyle('waiting').color).toBe('var(--color-warning)')
  })

  it('is light grey for a stopped Workflow and grey for a cancelled one, never the accent', () => {
    expect(pointStyle('stopped').color).toBe('var(--color-pale)')
    expect(pointStyle('cancelled').color).toBe('var(--color-muted)')
  })

  it('outlines a stopped point only, so it differs from a cancelled one beyond colour', () => {
    expect(pointStyle('stopped').outlined).toBe(true)
    for (const status of ['running', 'waiting', 'done', 'failed', 'cancelled'] as const) {
      expect(pointStyle(status).outlined).toBe(false)
    }
    expect(pointStyle('stopped').hollow).toBe(false)
  })

  it('is hollow for a Workflow in progress, running or waiting, plain otherwise', () => {
    expect(pointStyle('running').hollow).toBe(true)
    expect(pointStyle('waiting').hollow).toBe(true)
    for (const status of ['done', 'failed', 'stopped', 'cancelled'] as const) {
      expect(pointStyle(status).hollow).toBe(false)
    }
  })
})
