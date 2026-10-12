// What the cost charts and the Usage tab share to break a cost down
// (milestone 7c, spec #214): a chart's series, the token kinds and the
// models, dearest first.

import type { Cost } from '../bindings/Cost'
import type { KindCosts } from '../bindings/KindCosts'

/** One series of a stacked chart. */
export interface CostSeries {
  /** The key of the series' value in each bar's `values`. */
  key: string
  label: string
}

/** The token kinds of a cost, in stack order; `unsplit` is the part of a
 * recorded total the Source did not split by kind. */
export const KIND_SERIES: { key: keyof KindCosts; label: string }[] = [
  { key: 'input', label: 'Input' },
  { key: 'output', label: 'Output' },
  { key: 'cache_read', label: 'Cache read' },
  { key: 'cache_write', label: 'Cache write' },
  { key: 'unsplit', label: 'Unsplit' },
]

/** The series of the calls that name no model. */
export const UNKNOWN_MODEL = 'Unknown model'

/** One series per model of `entries`, the dearest first, then by name; the
 * same model through two providers is one series, calls with no model are
 * [`UNKNOWN_MODEL`]. */
export function modelSeries(entries: { model: string | null; cost: Cost }[]): CostSeries[] {
  const totals = new Map<string, number>()
  for (const entry of entries) {
    const model = entry.model ?? UNKNOWN_MODEL
    totals.set(model, (totals.get(model) ?? 0) + (entry.cost.usd ?? 0))
  }
  return [...totals.entries()]
    .sort(([modelA, totalA], [modelB, totalB]) => totalB - totalA || modelA.localeCompare(modelB))
    .map(([model]) => ({ key: model, label: model }))
}
