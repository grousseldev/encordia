// A Workflow's or a step's status as a coloured word (milestone 6, spec
// #97): the two status enums share their words, so one badge shows both. The
// colours come from `statusTone`, the one table of them (ADR 0050).

import { statusTone, type Fill, type Status, type Tone } from '../lib/statusTone'

const TINT: Record<Tone, string> = {
  info: 'bg-info/15 text-info',
  success: 'bg-success/15 text-success',
  warning: 'bg-warning/15 text-warning',
  error: 'bg-error/15 text-error',
  muted: 'bg-muted/15 text-muted',
  pale: 'bg-pale/15 text-pale',
}

const OUTLINE: Record<Tone, string> = {
  info: 'border-info text-info',
  success: 'border-success text-success',
  warning: 'border-warning text-warning',
  error: 'border-error text-error',
  muted: 'border-muted text-muted',
  pale: 'border-pale text-pale',
}

const SOLID: Record<Tone, string> = {
  info: 'bg-info text-canvas',
  success: 'bg-success text-canvas',
  warning: 'bg-warning text-canvas',
  error: 'bg-error text-canvas',
  muted: 'bg-muted text-canvas',
  pale: 'bg-pale text-canvas',
}

const FILLS: Record<Fill, Record<Tone, string>> = {
  tint: TINT,
  outline: OUTLINE,
  solid: SOLID,
}

export function StatusBadge({ status }: { status: Status }) {
  const { tone, fill } = statusTone(status)
  return (
    <span className={`rounded border border-transparent px-1.5 py-0.5 text-xs font-medium ${FILLS[fill][tone]}`}>
      {status}
    </span>
  )
}
