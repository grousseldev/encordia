// Where a click on a step of the Workflow graph goes. The step row holds
// every rule (which buttons the panel offers comes from its fields); this is
// only the click target.

import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { terminalPath } from './format'

/** The Terminal page to open straight away when the step's Terminal runs
 * (an interactive step's or a Takeover's), else `null`: the click opens the
 * step's panel. For a click on an item of a repeated step, the step's
 * Terminal is the current item's: any other item opens its panel. */
export function stepClickPath(row: WorkflowStepRow, itemId: string | null = null): string | null {
  if (itemId !== null && row.current_item !== itemId) return null
  return row.terminal?.state === 'running' ? terminalPath(row.terminal.id) : null
}
