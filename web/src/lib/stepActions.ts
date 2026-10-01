// Where a click on a step of the Workflow graph goes. The step row holds
// every rule (which buttons the panel offers comes from its fields); this is
// only the click target.

import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { terminalPath } from './format'

/** The Terminal page to open straight away when the step's Terminal runs
 * (an interactive step's or a Takeover's), else `null`: the click opens the
 * step's panel. */
export function stepClickPath(row: WorkflowStepRow): string | null {
  return row.terminal?.state === 'running' ? terminalPath(row.terminal.id) : null
}
