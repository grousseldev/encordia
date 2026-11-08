// The "trigger check" link on a session that is an agent check of a Trigger
// (milestone 10, ADR 0046): in the session tables and on the session page.
// It links to the trigger's page. Renders nothing for any other session.

import { Link } from 'react-router'
import type { SessionTriggerCheck } from '../bindings/SessionTriggerCheck'
import { triggerPath } from '../lib/format'

export interface TriggerCheckBadgeProps {
  check: SessionTriggerCheck | null
}

export function TriggerCheckBadge({ check }: TriggerCheckBadgeProps) {
  if (check === null) return null
  return (
    <Link
      to={triggerPath(check.project_id, check.name)}
      title={`Check of trigger ${check.name}`}
      // In a table row, which opens the session on click.
      onClick={(event) => event.stopPropagation()}
      className="ml-2 rounded bg-sky-100 px-1.5 py-0.5 text-xs text-sky-800 underline"
    >
      trigger check
    </Link>
  )
}
