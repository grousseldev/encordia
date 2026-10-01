// The Workflow page's side panel (milestone 6, spec #97): what a run
// recorded for one step: its status, dates, session link, failure reason
// and deliverable, for a step waiting for its gate the gate to approve or
// refuse it, and the actions on its Terminal (milestone 6b, spec #109). The
// failure and the deliverable are text a Source wrote: rendered as
// plain text (React escapes it), never as HTML.

import type { ReactNode } from 'react'
import { Link } from 'react-router'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { formatTimestamp, sessionPath } from '../lib/format'
import { StatusBadge } from './StatusBadge'
import { StepActions, type StepActionsProps } from './StepActions'
import { StepGate, type StepGateProps } from './StepGate'

export interface WorkflowStepPanelProps {
  row: WorkflowStepRow
  /** What the gate of a step waiting for its gate does; unused otherwise. */
  gate: StepGateProps
  /** What the Terminal actions do. */
  actions: StepActionsProps
}

export function WorkflowStepPanel({ row, gate, actions }: WorkflowStepPanelProps) {
  return (
    <aside className="w-96 shrink-0 overflow-y-auto border-l border-neutral-200 p-4 text-sm">
      <h2 className="text-base font-semibold">{row.step.id}</h2>
      <div className="mt-2">
        <Field label="Status">
          <span className="flex items-center justify-end gap-1">
            <StatusBadge status={row.status} />
            {row.taken_over_at !== null && (
              <span className="rounded bg-violet-100 px-1.5 py-0.5 text-[11px] font-medium text-violet-800">
                taken over
              </span>
            )}
          </span>
        </Field>
        <Field label="Started">{formatDate(row.started_at)}</Field>
        <Field label="Ended">{formatDate(row.ended_at)}</Field>
        <Field label="Session">
          {row.session === null ? (
            <span className="text-neutral-500">No session yet</span>
          ) : (
            <Link
              to={sessionPath(row.session.source, row.session.session_id)}
              className="underline"
            >
              Open the session
            </Link>
          )}
        </Field>
      </div>
      {row.failure !== null &&
        (row.taken_over_at === null ? (
          <>
            <h3 className="mt-4 font-medium text-red-700">Failure</h3>
            <p className="mt-2 break-words text-red-700">{row.failure}</p>
          </>
        ) : (
          // The Archive keeps the reason of a failure the user then took
          // over: history, not a current error.
          <p className="mt-4 break-words text-neutral-500">
            {`Failed before takeover: ${row.failure}`}
          </p>
        ))}
      <h3 className="mt-4 font-medium">Deliverable</h3>
      {row.deliverable === null ? (
        <p className="mt-2 text-neutral-500">No deliverable yet.</p>
      ) : (
        <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-neutral-50 p-2 font-mono text-xs">
          {row.deliverable}
        </pre>
      )}
      <StepActions row={row} {...actions} />
      {row.waiting_for === 'gate' && (
        // A new deliverable (the refusal was taken into account) or another
        // step starts a fresh form: the old comment is not asked again.
        <StepGate key={`${row.step.id}\n${row.deliverable}`} {...gate} />
      )}
    </aside>
  )
}

/** A date, or a dash for a step that has not started or ended. */
function formatDate(value: string | null): string {
  return value === null ? '—' : formatTimestamp(value)
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-neutral-100 py-1">
      <span className="shrink-0 text-neutral-500">{label}</span>
      <span className="break-words text-right">{children}</span>
    </div>
  )
}
