// What the Home's "Workflows in progress" block says on a row's second line
// (spec #344): what the Workflow waits for, which steps run, or why and when
// it was stopped. A pure rule on the row the server gives.

import type { InProgressWorkflowRow } from '../bindings/InProgressWorkflowRow'
import { formatTimestamp } from './format'
import type { Status } from './statusTone'

/** `step spec`, or `step build, item t2` for an item of a repeated step. */
function unitLabel(unit: { step_id: string; item_id: string | null }): string {
  return unit.item_id === null
    ? `step ${unit.step_id}`
    : `step ${unit.step_id}, item ${unit.item_id}`
}

function sentence(parts: string[]): string {
  const [first, ...rest] = parts
  return [first, ...rest.map((part) => part.charAt(0).toLowerCase() + part.slice(1))].join('; ')
}

/** The second line of a Workflow's row. Empty for a status the Home does not
 * list (`failed`, `done`, `cancelled`). */
export function workflowActivity(row: InProgressWorkflowRow): string {
  if (row.status === 'waiting') {
    return sentence(
      row.waiting.map((unit) =>
        unit.waiting_for === 'gate'
          ? `Waiting for the Gate of ${unitLabel(unit)}`
          : `Waiting for you in the Terminal of ${unitLabel(unit)}`,
      ),
    )
  }
  if (row.status === 'running') {
    return row.running.length === 0
      ? 'Starting the next step'
      : sentence(row.running.map((unit) => `Running ${unitLabel(unit)}`))
  }
  if (row.status === 'stopped' && row.stopped !== null) {
    const when = formatTimestamp(row.stopped.at)
    return row.stopped.reason === 'user'
      ? `Stopped by you on ${when}`
      : `Stopped when serve stopped, on ${when}`
  }
  return ''
}

const SUMMARY_ORDER: Status[] = ['running', 'waiting', 'stopped']

/** How many Workflows have each status: `running`, `waiting` and `stopped`
 * first, in that order, then any other status in first-appearance order;
 * statuses with none are left out. */
export function statusSummary(workflows: { status: Status }[]): { status: Status; count: number }[] {
  const counts = new Map<Status, number>()
  for (const { status } of workflows) counts.set(status, (counts.get(status) ?? 0) + 1)
  const rank = (status: Status) => {
    const index = SUMMARY_ORDER.indexOf(status)
    return index === -1 ? SUMMARY_ORDER.length : index
  }
  return [...counts]
    .map(([status, count]) => ({ status, count }))
    .sort((a, b) => rank(a.status) - rank(b.status))
}
