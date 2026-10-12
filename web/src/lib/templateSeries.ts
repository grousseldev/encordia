// The Workflows of a template as the Workflows tab charts them (milestone 7c,
// spec #214): a range of the series, the figures of each step matched by id
// across Workflows with a gap where a Workflow has none, the stacks of the
// "Cost per workflow" chart, the template-change marks and the style of a
// Workflow's point by status. Pure: the charts only draw what is computed
// here.

import type { Cost } from '../bindings/Cost'
import type { TemplateStepStats } from '../bindings/TemplateStepStats'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import type { WorkflowStatus } from '../bindings/WorkflowStatus'
import { formatCacheHitRate, formatCost, formatDurationMs, formatTokens } from './format'

/** How many Workflows the charts show: the last 20 or 50, or all. */
export type Range = '20' | '50' | 'all'

export const RANGES: [Range, string][] = [
  ['20', 'Last 20'],
  ['50', 'Last 50'],
  ['all', 'All'],
]

export const DEFAULT_RANGE: Range = '20'

/** The last Workflows of a series in launch order that `range` keeps. */
export function inRange(rows: TemplateWorkflowRow[], range: Range): TemplateWorkflowRow[] {
  return range === 'all' ? rows : rows.slice(-Number(range))
}

/** A figure of a step the "Per step" view can follow. */
export type StepMetric = 'cost' | 'active' | 'waiting' | 'rework' | 'peak_context' | 'cache_hit'

/** The figure of a started step: USD, milliseconds, tokens or a rate;
 * `null` when it is unknown. */
const STEP_METRICS: Record<StepMetric, (step: TemplateStepStats) => number | null> = {
  cost: (step) => step.stats?.cost.usd ?? null,
  active: (step) => step.stats?.active_ms ?? null,
  waiting: (step) => (step.stats ? step.stats.elapsed_ms - step.stats.active_ms : null),
  rework: (step) => step.stats?.rework_cost?.usd ?? null,
  peak_context: (step) => step.stats?.peak_context ?? null,
  cache_hit: (step) => step.stats?.cache_hit_rate ?? null,
}

/** The cost behind a cost figure of a step, its kind and its unknown calls
 * with it: what a cost is written from ([`formatCost`]). */
const STEP_COSTS: Partial<Record<StepMetric, (step: TemplateStepStats) => Cost | null>> = {
  cost: (step) => step.stats?.cost ?? null,
  rework: (step) => step.stats?.rework_cost ?? null,
}

export interface StepSeries {
  id: string
  /** One value per Workflow, in the order of the rows: `null` (a gap, never
   * a zero) where the Workflow has no such step, the step has not started
   * or its figure is unknown. */
  values: (number | null)[]
}

/** The series of every step, matched by id across `rows`, in the order the
 * steps first appear. */
export function stepSeries(rows: TemplateWorkflowRow[], metric: StepMetric): StepSeries[] {
  const ids: string[] = []
  for (const row of rows) {
    for (const step of row.steps) {
      if (!ids.includes(step.id)) ids.push(step.id)
    }
  }
  return ids.map((id) => ({
    id,
    values: rows.map((row) => {
      const step = row.steps.find((candidate) => candidate.id === id)
      return step === undefined ? null : STEP_METRICS[metric](step)
    }),
  }))
}

/** The metrics of the "Per step" selector, Cost first (the default). */
export const STEP_METRIC_OPTIONS: [StepMetric, string][] = [
  ['cost', 'Cost'],
  ['active', 'Active'],
  ['waiting', 'Waiting'],
  ['rework', 'Rework'],
  ['peak_context', 'Peak context'],
  ['cache_hit', 'Cache hit'],
]

export const DEFAULT_STEP_METRIC: StepMetric = 'cost'

/** A figure of a step that is not a cost, in its own unit: a duration,
 * tokens or a percentage. */
function formatStepNumber(metric: StepMetric, value: number): string {
  if (metric === 'active' || metric === 'waiting') return formatDurationMs(value)
  if (metric === 'peak_context') return formatTokens(value)
  return formatCacheHitRate(value)
}

/** The figure of `row` in the Workflow at `index`: a cost in its kind with
 * its `+?` mark ([`formatCost`]), a duration, tokens or a percentage; a
 * dash for a gap. */
export function stepFigureText(metric: StepMetric, row: StepRow, index: number): string {
  const value = row.values[index] ?? null
  if (value === null) return '—'
  const cost = row.costs[index] ?? null
  return cost === null ? formatStepNumber(metric, value) : formatCost(cost)
}

/** `min – max` of a row, each written as [`stepFigureText`] writes the
 * Workflow's figure it comes from; one figure for a flat row, a dash for a
 * row with no figure. */
export function stepScaleText(metric: StepMetric, row: StepRow): string {
  if (row.min === null || row.max === null) return '—'
  const min = stepFigureText(metric, row, row.values.indexOf(row.min))
  const max = stepFigureText(metric, row, row.values.indexOf(row.max))
  return min === max ? min : `${min} – ${max}`
}

/** What happened to a step over the Workflows shown. */
export interface StepCounters {
  failures: number
  retries: number
  takeovers: number
  /** `null` when no Workflow shown recorded the count (launched before the
   * Status history existed). */
  gateRefusals: number | null
}

/** One row of the "Per step" view: a step drawn on its own scale. */
export interface StepRow {
  id: string
  /** The figure of the step in each Workflow, as `stepSeries` gives it. */
  values: (number | null)[]
  /** For a cost metric (Cost, Rework), the cost each value comes from,
   * with its kind and unknown calls; `null` for a gap and for any other
   * metric. */
  costs: (Cost | null)[]
  /** The row's scale: its smallest and largest known value, `null` when no
   * Workflow has a known one. */
  min: number | null
  max: number | null
  /** Where each value falls on the row, from 0 (min) to 1 (max); a flat row
   * (one known value, or all equal) is drawn at 0.5; `null` for a gap. */
  positions: (number | null)[]
  counters: StepCounters
}

/** The row of every step over `rows`, each on its own scale, with the
 * counters of the step added up over those Workflows. */
export function stepRows(rows: TemplateWorkflowRow[], metric: StepMetric): StepRow[] {
  const costOf = STEP_COSTS[metric]
  return stepSeries(rows, metric).map(({ id, values }) => {
    const known = values.filter((value): value is number => value !== null)
    const min = known.length === 0 ? null : Math.min(...known)
    const max = known.length === 0 ? null : Math.max(...known)
    const positions = values.map((value) => {
      if (value === null || min === null || max === null) return null
      return max === min ? 0.5 : (value - min) / (max - min)
    })
    const costs = rows.map((row, index) => {
      const step = row.steps.find((candidate) => candidate.id === id)
      return costOf === undefined || step === undefined || values[index] === null
        ? null
        : costOf(step)
    })
    return { id, values, costs, min, max, positions, counters: stepCounters(rows, id) }
  })
}

/** The counters of step `id` over the Workflows that started it. */
function stepCounters(rows: TemplateWorkflowRow[], id: string): StepCounters {
  const counters: StepCounters = { failures: 0, retries: 0, takeovers: 0, gateRefusals: null }
  for (const row of rows) {
    const stats = row.steps.find((step) => step.id === id)?.stats
    if (stats === undefined || stats === null) continue
    counters.failures += stats.failures
    counters.retries += stats.retries
    counters.takeovers += stats.takeovers
    if (stats.gate_refusals !== null) {
      counters.gateRefusals = (counters.gateRefusals ?? 0) + stats.gate_refusals
    }
  }
  return counters
}

/** How the bars of "Cost per workflow" are stacked. */
export type CostStacking = 'step' | 'model' | 'kind'

export const COST_STACKINGS: [CostStacking, string][] = [
  ['step', 'Step'],
  ['model', 'Model'],
  ['kind', 'Token kind'],
]

export interface CostSeries {
  /** The key of the series' value in each bar's `values`. */
  key: string
  label: string
}

/** What a chart's bar says of its Workflow, whatever the figure drawn. */
export interface WorkflowBar {
  id: number
  name: string
  status: WorkflowStatus
  startedAt: string
  endedAt: string | null
  templateChanged: boolean
}

export interface CostBar extends WorkflowBar {
  /** USD of each series; `null` is a step the Workflow has not got or that
   * has no known cost, a gap. */
  values: Record<string, number | null>
  /** The Workflow's cost in USD, where its point sits; `null` when none of
   * it is known. */
  total: number | null
  /** The Workflow's cost, with its kind and the LLM calls that could not be
   * priced: what its figures are written from. */
  cost: Cost
}

export interface CostChart {
  series: CostSeries[]
  bars: CostBar[]
}

const UNKNOWN_MODEL = 'Unknown model'

const KIND_SERIES: CostSeries[] = [
  { key: 'input', label: 'Input' },
  { key: 'output', label: 'Output' },
  { key: 'cache_read', label: 'Cache read' },
  { key: 'cache_write', label: 'Cache write' },
  { key: 'unsplit', label: 'Unsplit' },
]

/** What a Workflow adds to each series of the stacking. */
function contributions(
  row: TemplateWorkflowRow,
  stacking: CostStacking,
  series: CostSeries[],
): Record<string, number | null> {
  if (stacking === 'step') {
    return Object.fromEntries(
      series.map(({ key }) => {
        const step = row.steps.find((candidate) => candidate.id === key)
        return [key, step === undefined ? null : STEP_METRICS.cost(step)]
      }),
    )
  }
  if (stacking === 'kind') {
    return Object.fromEntries(
      series.map(({ key }) => [key, row.cost_by_kind[key as keyof typeof row.cost_by_kind]]),
    )
  }
  const values: Record<string, number | null> = Object.fromEntries(
    series.map(({ key }) => [key, 0]),
  )
  for (const entry of row.by_model) {
    const model = entry.model ?? UNKNOWN_MODEL
    values[model] = (values[model] ?? 0) + (entry.cost.usd ?? 0)
  }
  return values
}

/** The series of a stacking over `rows`: the steps in order of appearance,
 * the models dearest first, or the fixed token kinds. */
function seriesOf(rows: TemplateWorkflowRow[], stacking: CostStacking): CostSeries[] {
  if (stacking === 'kind') return KIND_SERIES
  if (stacking === 'step') return stepSeries(rows, 'cost').map(({ id }) => ({ key: id, label: id }))
  const totals = new Map<string, number>()
  for (const row of rows) {
    for (const entry of row.by_model) {
      const model = entry.model ?? UNKNOWN_MODEL
      totals.set(model, (totals.get(model) ?? 0) + (entry.cost.usd ?? 0))
    }
  }
  return [...totals.entries()]
    .sort(([modelA, totalA], [modelB, totalB]) => totalB - totalA || modelA.localeCompare(modelB))
    .map(([model]) => ({ key: model, label: model }))
}

/** The bars of "Cost per workflow", one per Workflow of `rows` on one
 * common scale, stacked by step, model or token kind. */
export function costChart(rows: TemplateWorkflowRow[], stacking: CostStacking): CostChart {
  const series = seriesOf(rows, stacking)
  return {
    series,
    bars: rows.map((row) => ({
      id: row.id,
      name: row.name,
      status: row.status,
      startedAt: row.started_at,
      endedAt: row.ended_at,
      templateChanged: row.template_changed,
      values: contributions(row, stacking, series),
      total: row.cost.usd,
      cost: row.cost,
    })),
  }
}

/** How the bars of "Time per workflow" split the Waiting time: in one piece
 * or by cause. */
export type TimeBreakdown = 'total' | 'cause'

export const TIME_BREAKDOWNS: [TimeBreakdown, string][] = [
  ['total', 'Total'],
  ['cause', 'By cause'],
]

export interface TimeBar extends WorkflowBar {
  /** Milliseconds of each series, never a gap: the time of a Workflow is
   * always known (its causes can be "not recorded"). */
  values: Record<string, number>
  /** The Workflow's Elapsed time. */
  total: number
}

export interface TimeChart {
  series: CostSeries[]
  bars: TimeBar[]
}

const WAITING_CAUSES: {
  key: keyof TemplateWorkflowRow['waiting']
  series: string
  label: string
}[] = [
  { key: 'gate_ms', series: 'gate', label: 'Gate' },
  { key: 'user_ms', series: 'user', label: 'User' },
  { key: 'queue_ms', series: 'queue', label: 'Queue' },
  { key: 'stopped_ms', series: 'stopped', label: 'Stopped' },
  { key: 'other_ms', series: 'other', label: 'Other' },
  { key: 'not_recorded_ms', series: 'not_recorded', label: 'Not recorded' },
]

/** The bars of "Time per workflow", one per Workflow of `rows` on one common
 * scale: its Active time and its Waiting time (Elapsed minus Active), the
 * Waiting time split by cause on request, a cause no Workflow of `rows` has
 * left out. */
export function timeChart(rows: TemplateWorkflowRow[], breakdown: TimeBreakdown): TimeChart {
  const causes =
    breakdown === 'cause'
      ? WAITING_CAUSES.filter(({ key }) => rows.some((row) => row.waiting[key] > 0))
      : []
  const series: CostSeries[] = [
    { key: 'active', label: 'Active' },
    ...(breakdown === 'cause'
      ? causes.map(({ series: key, label }) => ({ key, label }))
      : [{ key: 'waiting', label: 'Waiting' }]),
  ]
  return {
    series,
    bars: rows.map((row) => ({
      id: row.id,
      name: row.name,
      status: row.status,
      startedAt: row.started_at,
      endedAt: row.ended_at,
      templateChanged: row.template_changed,
      values: {
        active: row.active_ms,
        ...(breakdown === 'cause'
          ? Object.fromEntries(causes.map(({ key, series: name }) => [name, row.waiting[key]]))
          : { waiting: row.elapsed_ms - row.active_ms }),
      },
      total: row.elapsed_ms,
    })),
  }
}

/** The ids of the Workflows whose frozen template differs from the previous
 * Workflow's of the series: the server compares them with the whole series,
 * so the first Workflow of a range can carry a mark. */
export function changeMarks(rows: TemplateWorkflowRow[]): number[] {
  return rows.filter((row) => row.template_changed).map((row) => row.id)
}

export interface PointStyle {
  color: string
  /** Drawn as a ring: the Workflow is in progress. */
  hollow: boolean
}

/** A Workflow's point: plain when done, red when failed, orange when
 * stopped, hollow while it runs or waits. */
export function pointStyle(status: WorkflowStatus): PointStyle {
  if (status === 'failed') return { color: '#dc2626', hollow: false }
  if (status === 'stopped') return { color: '#ea580c', hollow: false }
  return {
    color: '#171717',
    hollow: status === 'running' || status === 'waiting',
  }
}
