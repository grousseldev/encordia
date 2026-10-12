import { describe, expect, it } from 'vitest'
import type { CostPoint } from '../bindings/CostPoint'
import type { TimePoint } from '../bindings/TimePoint'
import { groupCostPoints, groupTimePoints, periodKey } from './costPeriods'

const NEW_YORK = 'America/New_York'
const PARIS = 'Europe/Paris'
const KOLKATA = 'Asia/Kolkata'
const AUCKLAND = 'Pacific/Auckland'

function point(at: string, overrides: Partial<CostPoint> = {}): CostPoint {
  return {
    at,
    in_workflow: false,
    model: 'model-a',
    provider: null,
    cost: { kind: 'estimated', usd: 1, unknown_calls: 0 },
    cost_by_kind: { input: 1, output: 0, cache_read: 0, cache_write: 0, unsplit: 0 },
    ...overrides,
  }
}

describe('periodKey', () => {
  it('groups by the local day across the spring DST change, a 23-hour day', () => {
    // New York jumps from 02:00 EST to 03:00 EDT on 2026-03-08.
    const days = [
      '2026-03-08T04:45:00Z', // 23:45 EST, March 7
      '2026-03-08T05:00:00Z', // 00:00 EST, March 8
      '2026-03-08T06:30:00Z', // 01:30 EST
      '2026-03-08T07:30:00Z', // 03:30 EDT
      '2026-03-09T03:45:00Z', // 23:45 EDT, March 8
      '2026-03-09T04:00:00Z', // 00:00 EDT, March 9
    ].map((at) => periodKey(at, 'day', NEW_YORK))

    expect(days).toEqual([
      '2026-03-07',
      '2026-03-08',
      '2026-03-08',
      '2026-03-08',
      '2026-03-08',
      '2026-03-09',
    ])
  })

  it('groups by the local day across the autumn DST change, a 25-hour day', () => {
    // Paris falls back from 03:00 CEST to 02:00 CET on 2026-10-25.
    const days = [
      '2026-10-24T21:45:00Z', // 23:45 CEST, October 24
      '2026-10-24T22:00:00Z', // 00:00 CEST, October 25
      '2026-10-25T00:30:00Z', // 02:30 CEST
      '2026-10-25T01:30:00Z', // 02:30 CET
      '2026-10-25T22:45:00Z', // 23:45 CET, October 25
      '2026-10-25T23:00:00Z', // 00:00 CET, October 26
    ].map((at) => periodKey(at, 'day', PARIS))

    expect(days).toEqual([
      '2026-10-24',
      '2026-10-25',
      '2026-10-25',
      '2026-10-25',
      '2026-10-25',
      '2026-10-26',
    ])
  })

  it('starts a month at the local midnight, in a zone behind and in a zone ahead of UTC', () => {
    expect(periodKey('2026-03-01T04:45:00Z', 'month', NEW_YORK)).toBe('2026-02')
    expect(periodKey('2026-03-01T05:00:00Z', 'month', NEW_YORK)).toBe('2026-03')
    // Kolkata is UTC+5:30: a quarter-hour bucket still lands on one side.
    expect(periodKey('2026-02-28T18:15:00Z', 'month', KOLKATA)).toBe('2026-02')
    expect(periodKey('2026-02-28T18:30:00Z', 'month', KOLKATA)).toBe('2026-03')
  })

  it('starts a week on Monday: Sunday belongs to the week before', () => {
    // 2026-03-02 is a Monday.
    expect(periodKey('2026-03-09T12:00:00Z', 'week', NEW_YORK)).toBe('2026-03-09')
    expect(periodKey('2026-03-02T05:00:00Z', 'week', NEW_YORK)).toBe('2026-03-02')
    // The same instant is Sunday in New York and already Monday in Auckland
    // (UTC+13): the week is the local one.
    expect(periodKey('2026-03-08T12:00:00Z', 'week', NEW_YORK)).toBe('2026-03-02')
    expect(periodKey('2026-03-08T12:00:00Z', 'week', AUCKLAND)).toBe('2026-03-09')
  })

  it('names a week by its Monday even when it starts in the previous year', () => {
    // 2027-01-01 is a Friday: its week began on Monday 2026-12-28.
    expect(periodKey('2027-01-01T12:00:00Z', 'week', PARIS)).toBe('2026-12-28')
  })
})

describe('groupCostPoints', () => {
  it('sums the buckets of a local day and fills the empty days between with zero', () => {
    const chart = groupCostPoints(
      [
        point('2026-03-07T04:45:00Z'), // March 6, New York
        point('2026-03-08T05:00:00Z'), // March 8
        point('2026-03-08T07:30:00Z', { cost: { kind: 'estimated', usd: 2, unknown_calls: 0 } }),
      ],
      'day',
      'workflow',
      NEW_YORK,
    )

    // An empty day has no cost at all: unknown, not a recorded zero.
    expect(chart.periods.map((period) => [period.key, period.cost])).toEqual([
      ['2026-03-06', { kind: 'estimated', usd: 1, unknown_calls: 0 }],
      ['2026-03-07', { kind: 'unknown', usd: null, unknown_calls: 0 }],
      ['2026-03-08', { kind: 'estimated', usd: 3, unknown_calls: 0 }],
    ])
  })

  it('stacks in and outside a workflow', () => {
    const chart = groupCostPoints(
      [
        point('2026-03-10T10:00:00Z', { in_workflow: true }),
        point('2026-03-10T10:15:00Z', {
          cost: { kind: 'estimated', usd: 4, unknown_calls: 0 },
        }),
      ],
      'day',
      'workflow',
      PARIS,
    )

    expect(chart.series.map((series) => series.label)).toEqual([
      'In a workflow',
      'Outside a workflow',
    ])
    expect(chart.periods[0].values).toEqual({ in_workflow: 1, outside_workflow: 4 })
  })

  it('stacks by model, the dearest model first, and names a call with no model', () => {
    const chart = groupCostPoints(
      [
        point('2026-03-10T10:00:00Z', { model: 'cheap' }),
        point('2026-03-10T10:15:00Z', {
          model: 'dear',
          cost: { kind: 'recorded', usd: 5, unknown_calls: 0 },
        }),
        point('2026-03-10T10:30:00Z', {
          model: null,
          cost: { kind: 'unknown', usd: null, unknown_calls: 2 },
        }),
        // The same model through two providers is one series.
        point('2026-03-10T10:45:00Z', { model: 'cheap', provider: 'anthropic' }),
      ],
      'day',
      'model',
      PARIS,
    )

    expect(chart.series.map((series) => series.label)).toEqual(['dear', 'cheap', 'Unknown model'])
    expect(chart.periods[0].values).toEqual({ dear: 5, cheap: 2, 'Unknown model': 0 })
    // Calls that could not be priced are counted, never added as zero silently.
    expect(chart.periods[0].cost.unknown_calls).toBe(2)
  })

  it('stacks by token kind, with the part the Source did not split', () => {
    const chart = groupCostPoints(
      [
        point('2026-03-10T10:00:00Z', {
          cost_by_kind: { input: 1, output: 2, cache_read: 3, cache_write: 4, unsplit: 0 },
        }),
        point('2026-03-10T10:15:00Z', {
          cost_by_kind: { input: 0, output: 0, cache_read: 0, cache_write: 0, unsplit: 5 },
        }),
      ],
      'month',
      'kind',
      PARIS,
    )

    expect(chart.series.map((series) => series.label)).toEqual([
      'Input',
      'Output',
      'Cache read',
      'Cache write',
      'Unsplit',
    ])
    expect(chart.periods[0].values).toEqual({
      input: 1,
      output: 2,
      cache_read: 3,
      cache_write: 4,
      unsplit: 5,
    })
  })

  it('is empty without a point', () => {
    expect(groupCostPoints([], 'week', 'model').periods).toEqual([])
  })
})

function timePoint(at: string, active_ms: number, waiting: Partial<TimePoint['waiting']> = {}): TimePoint {
  return {
    at,
    active_ms,
    waiting: {
      gate_ms: 0,
      user_ms: 0,
      queue_ms: 0,
      stopped_ms: 0,
      other_ms: 0,
      not_recorded_ms: 0,
      ...waiting,
    },
  }
}

describe('groupTimePoints', () => {
  it('sums the active and the waiting time of the buckets of a local day, whatever the cause, and fills empty days', () => {
    const periods = groupTimePoints(
      [
        timePoint('2026-03-07T04:45:00Z', 100, { gate_ms: 10 }), // March 6, New York
        timePoint('2026-03-08T05:00:00Z', 200, { user_ms: 20, other_ms: 5 }), // March 8
        timePoint('2026-03-08T07:30:00Z', 50, { not_recorded_ms: 7, queue_ms: 3, stopped_ms: 1 }),
      ],
      'day',
      NEW_YORK,
    )

    expect(periods).toEqual([
      { key: '2026-03-06', activeMs: 100, waitingMs: 10 },
      { key: '2026-03-07', activeMs: 0, waitingMs: 0 },
      { key: '2026-03-08', activeMs: 250, waitingMs: 36 },
    ])
  })

  it('groups by Monday-first week and by month at a month boundary in a zone ahead of UTC', () => {
    const points = [
      timePoint('2026-03-31T11:00:00Z', 1), // April 1, 00:00 in Auckland (UTC+13)
      timePoint('2026-03-31T10:45:00Z', 2), // March 31, 23:45 in Auckland
    ]

    expect(groupTimePoints(points, 'month', AUCKLAND).map((p) => [p.key, p.activeMs])).toEqual([
      ['2026-03', 2],
      ['2026-04', 1],
    ])
    expect(groupTimePoints(points, 'week', AUCKLAND).map((p) => [p.key, p.activeMs])).toEqual([
      ['2026-03-30', 3],
    ])
  })

  it('is empty without a point', () => {
    expect(groupTimePoints([], 'week')).toEqual([])
  })
})
