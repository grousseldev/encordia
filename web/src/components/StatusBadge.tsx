// A Workflow's or a step's status as a coloured word (milestone 6, spec
// #97): the two status enums share their words, so one badge shows both.

import type { StepStatus } from '../bindings/StepStatus'
import type { WorkflowStatus } from '../bindings/WorkflowStatus'

const STYLES: Record<StepStatus | WorkflowStatus, string> = {
  pending: 'bg-neutral-100 text-neutral-600',
  running: 'bg-blue-100 text-blue-800',
  waiting: 'bg-amber-100 text-amber-800',
  done: 'bg-green-100 text-green-800',
  failed: 'bg-red-100 text-red-800',
  stopped: 'bg-neutral-200 text-neutral-700',
  cancelled: 'bg-neutral-300 text-neutral-800',
}

export function StatusBadge({ status }: { status: StepStatus | WorkflowStatus }) {
  return (
    <span className={`rounded px-1.5 py-0.5 text-[11px] font-medium ${STYLES[status]}`}>
      {status}
    </span>
  )
}
