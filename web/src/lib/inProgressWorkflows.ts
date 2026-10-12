// The Workflows of a template that are still in progress (spec #236): the
// ones the template row's "In progress" button lists. `failed`, `done` and
// `cancelled` ones are over; `stopped` ones can still be resumed.

import type { WorkflowRow } from '../bindings/WorkflowRow'

/** The Workflows recorded under exactly `templateName` whose status is
 * `running`, `waiting` or `stopped`, in the order given (`null`, a list not
 * loaded yet, has none). */
export function inProgressWorkflows(
  workflows: WorkflowRow[] | null,
  templateName: string,
): WorkflowRow[] {
  return (workflows ?? []).filter(
    (workflow) =>
      workflow.template_name === templateName &&
      (workflow.status === 'running' ||
        workflow.status === 'waiting' ||
        workflow.status === 'stopped'),
  )
}
