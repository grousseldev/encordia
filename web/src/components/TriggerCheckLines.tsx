// The lines of a trigger's Last check, check in progress and Next due time,
// shared by its row (`ProjectTriggers`) and its page (`TriggerView`): spec
// #407, ticket #420. Nothing is shown when there is none of them.

import type { TriggerRow } from '../bindings/TriggerRow'
import { checkLines } from '../lib/triggerChecks'

export function TriggerCheckLines({
  trigger,
  className,
}: {
  trigger: Pick<TriggerRow, 'last_check' | 'checking_since' | 'next_due' | 'manual_only'>
  className: string
}) {
  const lines = checkLines(trigger, new Date())
  if (lines.length === 0) return null
  return (
    <p className={className}>
      {lines.map((line) => (
        <span key={line.text} title={line.title}>
          {line.text}
        </span>
      ))}
    </p>
  )
}
