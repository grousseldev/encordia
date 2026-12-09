// The one table from a status to its colour (ADR 0050): a tone (a semantic
// colour token of `index.css`) and a fill. The accent is never a status
// colour. `StatusBadge` draws it; a new status colour goes through here.

import type { StepStatus } from '../bindings/StepStatus'
import type { WorkflowStatus } from '../bindings/WorkflowStatus'

export type Status = StepStatus | WorkflowStatus
export type Tone = 'info' | 'success' | 'warning' | 'error' | 'muted' | 'pale'
export type Fill = 'tint' | 'outline' | 'solid'

export function statusTone(status: Status): { tone: Tone; fill: Fill } {
  switch (status) {
    case 'running':
      return { tone: 'info', fill: 'tint' }
    case 'done':
      return { tone: 'success', fill: 'tint' }
    case 'waiting':
      return { tone: 'warning', fill: 'tint' }
    case 'failed':
      return { tone: 'error', fill: 'tint' }
    case 'pending':
      return { tone: 'muted', fill: 'tint' }
    case 'stopped':
      return { tone: 'pale', fill: 'outline' }
    case 'cancelled':
      return { tone: 'muted', fill: 'solid' }
  }
}
