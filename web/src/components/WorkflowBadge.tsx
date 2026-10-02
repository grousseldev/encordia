// The "Workflow <name> · step <id>[ · item <item>]" link on a session that
// served a step (or an item) of a Workflow (specs #97, #123): in the session tables and on the session page.
// Renders nothing for a session no step ran.

import { Link } from 'react-router'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { workflowLabel, workflowPath } from '../lib/format'

export interface WorkflowBadgeProps {
  workflow: SessionWorkflow | null
}

export function WorkflowBadge({ workflow }: WorkflowBadgeProps) {
  if (workflow === null) return null
  return (
    <Link
      to={workflowPath(workflow.id)}
      // In a table row, which opens the session on click.
      onClick={(event) => event.stopPropagation()}
      className="ml-2 rounded bg-violet-100 px-1.5 py-0.5 text-xs text-violet-800 underline"
    >
      {workflowLabel(workflow)}
    </Link>
  )
}
