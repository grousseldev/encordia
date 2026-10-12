// The project's cost over time (milestone 7c, spec #214): the API's cost
// points, one per 15-minute UTC bucket, grouped by local day, week or month
// and stacked in a chosen way. Every real time-zone offset is a multiple of
// 15 minutes, so a bucket never straddles two local days. Periods are named
// by calendar date (no timestamp arithmetic), so a day of 23 or 25 hours at
// a DST change is still one day.

import type { Cost } from '../bindings/Cost'
import type { CostPoint } from '../bindings/CostPoint'
import type { TimePoint } from '../bindings/TimePoint'
import { addCosts, NO_COST } from './format'

export type Period = 'day' | 'week' | 'month'

/** How the bars are stacked: in or outside a Workflow, by model or by token
 * kind. */
export type Stacking = 'workflow' | 'model' | 'kind'

export const PERIODS: [Period, string][] = [
  ['day', 'Day'],
  ['week', 'Week'],
  ['month', 'Month'],
]

export const STACKINGS: [Stacking, string][] = [
  ['workflow', 'Workflow'],
  ['model', 'Model'],
  ['kind', 'Token kind'],
]

export interface CostSeries {
  /** The key of the series' value in each period's `values`. */
  key: string
  label: string
}

export interface CostPeriod {
  /** The period's first local day: `YYYY-MM-DD` (a week's Monday) or, for a
   * month, `YYYY-MM`. Periods sort by it. */
  key: string
  /** USD of each series, `0` when the period has none of it. */
  values: Record<string, number>
  /** The period's cost, its points' added up ([`addCosts`]): its kind and
   * the LLM calls that could not be priced, missing from the figures and
   * never counted as zero silently. */
  cost: Cost
}

export interface CostChart {
  series: CostSeries[]
  /** Every period from the first to the last point, empty ones included. */
  periods: CostPeriod[]
}

const IN_WORKFLOW = 'in_workflow'
const OUTSIDE_WORKFLOW = 'outside_workflow'
const UNKNOWN_MODEL = 'Unknown model'

const KIND_SERIES: CostSeries[] = [
  { key: 'input', label: 'Input' },
  { key: 'output', label: 'Output' },
  { key: 'cache_read', label: 'Cache read' },
  { key: 'cache_write', label: 'Cache write' },
  { key: 'unsplit', label: 'Unsplit' },
]

const DAY_FORMAT: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'numeric', day: 'numeric' }

/** `YYYY-MM-DD` of a calendar date. */
function isoDate(year: number, month: number, day: number): string {
  const pad = (value: number, width: number) => `${value}`.padStart(width, '0')
  return `${pad(year, 4)}-${pad(month, 2)}-${pad(day, 2)}`
}

/** The local calendar day of an instant in `timeZone` (the browser's when
 * absent), as `[year, month, day]`. */
function localDay(formatter: Intl.DateTimeFormat, ms: number): [number, number, number] {
  const parts = formatter.formatToParts(ms)
  const part = (type: string) => Number(parts.find((candidate) => candidate.type === type)?.value)
  return [part('year'), part('month'), part('day')]
}

function keyOf(
  formatter: Intl.DateTimeFormat,
  at: string | number,
  period: Period,
): string {
  const [year, month, day] = localDay(formatter, new Date(at).getTime())
  if (period === 'day') return isoDate(year, month, day)
  if (period === 'month') return isoDate(year, month, 1).slice(0, 7)
  // Monday first: back to the Monday on or before the day.
  const date = new Date(Date.UTC(year, month - 1, day))
  date.setUTCDate(date.getUTCDate() - ((date.getUTCDay() + 6) % 7))
  return isoDate(date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate())
}

/** The key of the period an instant falls in, in `timeZone` (the browser's
 * when absent). */
export function periodKey(at: string | number, period: Period, timeZone?: string): string {
  return keyOf(new Intl.DateTimeFormat('en-US', { ...DAY_FORMAT, timeZone }), at, period)
}

/** The key of the period after `key`. */
function nextKey(key: string, period: Period): string {
  const [year, month, day = 1] = key.split('-').map(Number)
  const date = new Date(Date.UTC(year, month - 1, day))
  if (period === 'month') date.setUTCMonth(date.getUTCMonth() + 1)
  else date.setUTCDate(date.getUTCDate() + (period === 'week' ? 7 : 1))
  const next = isoDate(date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate())
  return period === 'month' ? next.slice(0, 7) : next
}

/** The series of a stacking, in stack order: fixed for the workflow and
 * token kind stackings, the dearest model first for the model one. */
function seriesOf(points: CostPoint[], stacking: Stacking): CostSeries[] {
  if (stacking === 'workflow') {
    return [
      { key: IN_WORKFLOW, label: 'In a workflow' },
      { key: OUTSIDE_WORKFLOW, label: 'Outside a workflow' },
    ]
  }
  if (stacking === 'kind') return KIND_SERIES
  const totals = new Map<string, number>()
  for (const point of points) {
    const model = point.model ?? UNKNOWN_MODEL
    totals.set(model, (totals.get(model) ?? 0) + (point.cost.usd ?? 0))
  }
  return [...totals.entries()]
    .sort(([modelA, totalA], [modelB, totalB]) => totalB - totalA || modelA.localeCompare(modelB))
    .map(([model]) => ({ key: model, label: model }))
}

/** What a point adds to each series of the stacking. */
function contributions(point: CostPoint, stacking: Stacking): [string, number][] {
  if (stacking === 'workflow') {
    return [[point.in_workflow ? IN_WORKFLOW : OUTSIDE_WORKFLOW, point.cost.usd ?? 0]]
  }
  if (stacking === 'kind') {
    return KIND_SERIES.map(({ key }) => [key, point.cost_by_kind[key as keyof typeof point.cost_by_kind]])
  }
  return [[point.model ?? UNKNOWN_MODEL, point.cost.usd ?? 0]]
}

/** Groups the cost points by local day, week or month and stacks them. The
 * periods run without a gap from the first point's to the last point's; the
 * time zone is the browser's unless given (tests give one). */
export function groupCostPoints(
  points: CostPoint[],
  period: Period,
  stacking: Stacking,
  timeZone?: string,
): CostChart {
  const series = seriesOf(points, stacking)
  if (points.length === 0) return { series, periods: [] }

  const formatter = new Intl.DateTimeFormat('en-US', { ...DAY_FORMAT, timeZone })
  const byKey = new Map<string, CostPeriod>()
  const emptyPeriod = (key: string): CostPeriod => ({
    key,
    values: Object.fromEntries(series.map(({ key: seriesKey }) => [seriesKey, 0])),
    cost: NO_COST,
  })
  for (const point of points) {
    const key = keyOf(formatter, point.at, period)
    const entry = byKey.get(key) ?? emptyPeriod(key)
    for (const [seriesKey, usd] of contributions(point, stacking)) {
      entry.values[seriesKey] += usd
    }
    entry.cost = addCosts(entry.cost, point.cost)
    byKey.set(key, entry)
  }

  const keys = [...byKey.keys()].sort()
  const periods: CostPeriod[] = []
  for (let key = keys[0]; key <= keys[keys.length - 1]; key = nextKey(key, period)) {
    periods.push(byKey.get(key) ?? emptyPeriod(key))
  }
  return { series, periods }
}

/** The Active and Waiting time of the project's Workflows in one period. */
export interface TimePeriod {
  /** The period's key, as [`CostPeriod.key`]. */
  key: string
  activeMs: number
  /** Every cause of waiting added up, "not recorded" included. */
  waitingMs: number
}

/** Groups the time points by local day, week or month, as
 * [`groupCostPoints`] does: the periods run without a gap from the first
 * point's to the last point's. */
export function groupTimePoints(points: TimePoint[], period: Period, timeZone?: string): TimePeriod[] {
  if (points.length === 0) return []

  const formatter = new Intl.DateTimeFormat('en-US', { ...DAY_FORMAT, timeZone })
  const byKey = new Map<string, TimePeriod>()
  for (const point of points) {
    const key = keyOf(formatter, point.at, period)
    const entry = byKey.get(key) ?? { key, activeMs: 0, waitingMs: 0 }
    const { gate_ms, user_ms, queue_ms, stopped_ms, other_ms, not_recorded_ms } = point.waiting
    entry.activeMs += point.active_ms
    entry.waitingMs += gate_ms + user_ms + queue_ms + stopped_ms + other_ms + not_recorded_ms
    byKey.set(key, entry)
  }

  const keys = [...byKey.keys()].sort()
  const periods: TimePeriod[] = []
  for (let key = keys[0]; key <= keys[keys.length - 1]; key = nextKey(key, period)) {
    periods.push(byKey.get(key) ?? { key, activeMs: 0, waitingMs: 0 })
  }
  return periods
}
