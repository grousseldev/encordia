// The Step cost of a step or item in its Usage tab (milestone 7a, spec #214,
// ADR 0017): what the unit cost over every session it ran, earlier ones and
// subagents included, with its Cache hit rate, the cost by model and by
// token kind and, for a repeated step, the detail per item. All figures come
// from `UnitStats`, which the API computes; nothing is priced here.

import type { Cost } from '../bindings/Cost'
import type { KindCosts } from '../bindings/KindCosts'
import type { StepStatus } from '../bindings/StepStatus'
import type { UnitStats } from '../bindings/UnitStats'
import { formatCacheHitRate, formatCost, formatTokens } from '../lib/format'
import { CostText } from './CostText'
import { UsageField } from './SessionUsagePanel'

/** An item of a repeated step, with the figures it has (`null` until it
 * first starts: it then has no row). */
export interface StepCostItem {
  id: string
  status: StepStatus
  stats: UnitStats | null
}

export interface StepCostProps {
  stats: UnitStats
  /** The items of a repeated step, for the detail per item; omitted for a
   * step that does not repeat and for an item. */
  items?: StepCostItem[]
}

const KINDS: [keyof KindCosts, string][] = [
  ['input', 'Input cost'],
  ['output', 'Output cost'],
  ['cache_read', 'Cache read cost'],
  ['cache_write', 'Cache write cost'],
  ['unsplit', 'Unsplit cost'],
]

export function StepCost({ stats, items = [] }: StepCostProps) {
  const started = items.filter((item) => item.stats !== null)
  return (
    <section className="mt-2">
      <dl>
        <UsageField label="Step cost" value={<CostText cost={stats.cost} />} />
        <UsageField label="Cache hit rate" value={formatCacheHitRate(stats.cache_hit_rate)} />
      </dl>

      {stats.by_model.length > 0 && (
        <>
          <h3 className="mt-4 font-medium">By model</h3>
          <table className="mt-1 w-full text-left">
            <thead className="text-neutral-500">
              <tr>
                <th className="pr-2 font-normal">Model</th>
                <th className="pr-2 font-normal">Provider</th>
                <th className="pr-2 font-normal">Calls</th>
                <th className="pr-2 font-normal">Tokens</th>
                <th className="font-normal">Cost</th>
              </tr>
            </thead>
            <tbody>
              {stats.by_model.map((model) => (
                <tr key={`${model.provider ?? ''}/${model.model ?? ''}`}>
                  <td className="break-all pr-2">{model.model ?? '?'}</td>
                  <td className="pr-2">{model.provider ?? '—'}</td>
                  <td className="pr-2">{model.llm_calls}</td>
                  <td className="pr-2">
                    {formatTokens(
                      model.usage.input +
                        model.usage.output +
                        model.usage.cache_read +
                        model.usage.cache_write,
                    )}
                  </td>
                  <td>
                    <CostText cost={model.cost} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}

      <h3 className="mt-4 font-medium">By token kind</h3>
      <dl className="mt-1">
        {KINDS.filter(([kind]) => kind !== 'unsplit' || stats.cost_by_kind.unsplit > 0).map(
          ([kind, label]) => (
            <UsageField key={kind} label={label} value={kindCost(stats.cost, stats.cost_by_kind[kind])} />
          ),
        )}
      </dl>

      {started.length > 0 && (
        <>
          <h3 className="mt-4 font-medium">Per item</h3>
          <table className="mt-1 w-full text-left">
            <thead className="text-neutral-500">
              <tr>
                <th className="pr-2 font-normal">Item</th>
                <th className="pr-2 font-normal">Status</th>
                <th className="pr-2 font-normal">Cost</th>
                <th className="font-normal">Cache hit rate</th>
              </tr>
            </thead>
            <tbody>
              {started.map(({ id, status, stats: own }) => (
                <tr key={id} data-item={id}>
                  <td className="break-all pr-2">{id}</td>
                  <td className="pr-2">{status}</td>
                  <td className="pr-2">
                    <CostText cost={own?.cost} />
                  </td>
                  <td>{formatCacheHitRate(own?.cache_hit_rate ?? null)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  )
}

/** One kind's USD amount, shown like the total it belongs to: `~` for an
 * estimated total, `$?` for one with no known part. */
function kindCost(total: Cost, usd: number): string {
  return formatCost({ kind: total.kind, usd, unknown_calls: 0 })
}
