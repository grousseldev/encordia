// Where a click on a step of the Workflow graph goes, and which step or item
// the step's running Terminal belongs to. The step row holds every rule
// (which buttons the panel offers comes from its fields); this is only the
// click target and the Terminal's owner.

import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import type { WorkflowStepTerminal } from '../bindings/WorkflowStepTerminal'
import { terminalPath } from './format'

/** The step's Terminal while it runs (an interactive step's or a Takeover's),
 * else `null`. For an item of a repeated step, the step's Terminal is the
 * current item's: any other item has none. */
export function runningStepTerminal(
  row: WorkflowStepRow,
  itemId: string | null = null,
): WorkflowStepTerminal | null {
  if (itemId !== null && row.current_item !== itemId) return null
  return row.terminal?.state === 'running' ? row.terminal : null
}

/** The Terminal page to open straight away when the step's (or item's)
 * Terminal runs, else `null`: the click opens the panel. */
export function stepClickPath(row: WorkflowStepRow, itemId: string | null = null): string | null {
  const terminal = runningStepTerminal(row, itemId)
  return terminal === null ? null : terminalPath(terminal.id)
}
