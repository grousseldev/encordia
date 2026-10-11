// A cost as text, with the tooltip of its `+?` mark when calls of a model the
// Price history does not know are missing from it (ADR 0017): the number of
// those calls. The text is `formatCost`'s.

import type { Cost } from '../bindings/Cost'
import { formatCost, unknownCallsTitle } from '../lib/format'

export function CostText({ cost }: { cost: Cost | undefined }) {
  const title = unknownCallsTitle(cost)
  const text = formatCost(cost)
  return title === undefined ? <>{text}</> : <span title={title}>{text}</span>
}
