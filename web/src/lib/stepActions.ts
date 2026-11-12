// Where a click on a step of the Workflow graph goes, and whose fields the
// panel's gate and actions read. A repeated step has no fields of its own to
// act on (ADR 0010, spec #138): its gate, Terminal and actions live on each
// of its items, so an item is acted on from its own row, whichever item it
// is. The row holds every rule (which buttons the panel offers comes from
// its fields); this is only the click target and the owner of the fields.

import type { WorkflowItemRow } from '../bindings/WorkflowItemRow'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import type { WorkflowStepTerminal } from '../bindings/WorkflowStepTerminal'
import { terminalPath } from './format'

/** What a step that does not repeat and an item of a repeated step both
 * carry: the fields the gate and the actions are drawn from. */
export type OwnUnit = Pick<
  WorkflowItemRow,
  'waiting_for' | 'in_step_terminal' | 'can_take_over' | 'can_retry' | 'session' | 'terminal'
>

/** The unit the gate and actions of the shown step or item are read from:
 * the step when it does not repeat, the item of a repeated step; `null` for
 * a repeated step shown without an item, and for an item it does not have. */
export function ownUnit(row: WorkflowStepRow, itemId: string | null = null): OwnUnit | null {
  if (row.step.for_each === null) return row
  return row.items?.find((item) => item.id === itemId) ?? null
}

/** The Terminal of the step or item while it runs (an interactive one's or
 * a Takeover's), else `null`. */
export function runningStepTerminal(
  row: WorkflowStepRow,
  itemId: string | null = null,
): WorkflowStepTerminal | null {
  const terminal = ownUnit(row, itemId)?.terminal
  return terminal?.state === 'running' ? terminal : null
}

/** The Terminal page to open straight away when the step's (or item's)
 * Terminal runs, else `null`: the click opens the panel. */
export function stepClickPath(row: WorkflowStepRow, itemId: string | null = null): string | null {
  const terminal = runningStepTerminal(row, itemId)
  return terminal === null ? null : terminalPath(terminal.id)
}
