// What the Workflow header reads of the Firing that launched it (milestone
// 10, spec #387): a Workflow-end trigger's Subject is the ended Workflow, which
// that Firing's `workflow-id` value names.

import type { Firing } from '../bindings/Firing'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { WorkflowTriggerLink } from '../bindings/WorkflowTriggerLink'

/** The Workflow a Workflow-end Firing is about: its `workflow-id` value, when
 * it is also its Subject; `null` for any other Firing. */
export function firingEndedWorkflow(firing: Firing): number | null {
  const ended = firing.values['workflow-id']
  return ended !== undefined && ended === firing.subject && /^\d+$/.test(ended)
    ? Number(ended)
    : null
}

/** The id of the Workflow that ended and fired the trigger for `link`, read
 * from the Firing of `link` among the trigger's; `null` when the trigger is
 * not read yet, the launch has no Subject, or the Subject is not an ended
 * Workflow. */
export function endedWorkflowId(
  link: WorkflowTriggerLink,
  detail: TriggerDetail | null,
): number | null {
  if (detail === null || link.subject === null) return null
  const fired = detail.firings.find((firing) => firing.id === link.firing_id)
  return fired === undefined ? null : firingEndedWorkflow(fired)
}
