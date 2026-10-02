// The Workflow page's side panel (milestone 6, spec #97): what a run
// recorded for one step: its status, dates, session link, failure reason
// and deliverable, for a step waiting for its gate the gate to approve or
// refuse it, and the actions on its Terminal (milestone 6b, spec #109). For
// an item of a repeated step (`itemId`, spec #123) the panel shows the
// item's own status, dates, prompt, session, failure and deliverable; the
// gate and the actions are the step's, which act on its current item, so
// only that item offers them. The sessions a step or item ran before its
// current one (replaced by a Retry or a Resume, spec #123) are listed, each
// linking to its page. The prompt, the failure and the deliverable
// are text a Source or a model wrote: rendered as plain text (React escapes
// it), never as HTML.

import type { ReactNode } from 'react'
import { Link } from 'react-router'
import type { StepStatus } from '../bindings/StepStatus'
import type { WorkflowEarlierSession } from '../bindings/WorkflowEarlierSession'
import type { WorkflowSession } from '../bindings/WorkflowSession'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { formatTimestamp, sessionPath } from '../lib/format'
import { StatusBadge } from './StatusBadge'
import { StepActions, type StepActionsProps } from './StepActions'
import { StepGate, type StepGateProps } from './StepGate'

export interface WorkflowStepPanelProps {
  row: WorkflowStepRow
  /** The item of the repeated step `row` to show, if any; an id the step has
   * no item for shows the step. */
  itemId?: string | null
  /** What the gate of a step waiting for its gate does; unused otherwise. */
  gate: StepGateProps
  /** What the Terminal actions do. */
  actions: StepActionsProps
}

/** What the panel shows of a step, or of one of its items. */
interface Unit {
  title: string
  status: StepStatus
  takenOverAt: string | null
  startedAt: string | null
  endedAt: string | null
  session: WorkflowSession | null
  failure: string | null
  deliverable: string | null
  /** The item's prompt; `null` for a step. */
  prompt: string | null
  /** The sessions it ran before its current one. */
  earlierSessions: WorkflowEarlierSession[]
  /** The step's gate and actions apply to it. */
  acting: boolean
}

function unitOf(row: WorkflowStepRow, itemId: string | null): Unit {
  const item = itemId === null ? undefined : row.items?.find((candidate) => candidate.id === itemId)
  if (item === undefined) {
    return {
      title: row.step.id,
      status: row.status,
      takenOverAt: row.taken_over_at,
      startedAt: row.started_at,
      endedAt: row.ended_at,
      session: row.session,
      failure: row.failure,
      deliverable: row.deliverable,
      prompt: null,
      earlierSessions: row.earlier_sessions,
      acting: true,
    }
  }
  return {
    title: `${row.step.id} · ${item.id}`,
    status: item.status,
    takenOverAt: item.taken_over_at,
    startedAt: item.started_at,
    endedAt: item.ended_at,
    session: item.session,
    failure: item.failure,
    deliverable: item.deliverable,
    prompt: item.prompt,
    earlierSessions: item.earlier_sessions,
    acting: row.current_item === item.id,
  }
}

export function WorkflowStepPanel({ row, itemId = null, gate, actions }: WorkflowStepPanelProps) {
  const unit = unitOf(row, itemId)
  return (
    <aside className="w-96 shrink-0 overflow-y-auto border-l border-neutral-200 p-4 text-sm">
      <h2 className="text-base font-semibold">{unit.title}</h2>
      <div className="mt-2">
        <Field label="Status">
          <span className="flex items-center justify-end gap-1">
            <StatusBadge status={unit.status} />
            {unit.takenOverAt !== null && (
              <span className="rounded bg-violet-100 px-1.5 py-0.5 text-[11px] font-medium text-violet-800">
                taken over
              </span>
            )}
          </span>
        </Field>
        <Field label="Started">{formatDate(unit.startedAt)}</Field>
        <Field label="Ended">{formatDate(unit.endedAt)}</Field>
        <Field label="Session">
          {unit.session === null ? (
            <span className="text-neutral-500">No session yet</span>
          ) : (
            <Link
              to={sessionPath(unit.session.source, unit.session.session_id)}
              className="underline"
            >
              Open the session
            </Link>
          )}
        </Field>
      </div>
      {unit.prompt !== null && (
        <>
          <h3 className="mt-4 font-medium">Prompt</h3>
          <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-neutral-50 p-2 font-mono text-xs">
            {unit.prompt}
          </pre>
        </>
      )}
      {unit.failure !== null &&
        (unit.takenOverAt === null ? (
          <>
            <h3 className="mt-4 font-medium text-red-700">Failure</h3>
            <p className="mt-2 break-words text-red-700">{unit.failure}</p>
          </>
        ) : (
          // The Archive keeps the reason of a failure the user then took
          // over: history, not a current error.
          <p className="mt-4 break-words text-neutral-500">
            {`Failed before takeover: ${unit.failure}`}
          </p>
        ))}
      <h3 className="mt-4 font-medium">Deliverable</h3>
      {unit.deliverable === null ? (
        <p className="mt-2 text-neutral-500">No deliverable yet.</p>
      ) : (
        <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-neutral-50 p-2 font-mono text-xs">
          {unit.deliverable}
        </pre>
      )}
      <EarlierSessions sessions={unit.earlierSessions} />
      {unit.acting && <StepActions row={row} {...actions} />}
      {unit.acting && row.waiting_for === 'gate' && (
        // A new deliverable (the refusal was taken into account) or another
        // step or item starts a fresh form: the old comment is not asked again.
        <StepGate key={`${row.step.id}\n${row.current_item}\n${unit.deliverable}`} {...gate} />
      )}
    </aside>
  )
}

/** The sessions a step or item ran before its current one, oldest first as
 * the server lists them: the session's page, when a Retry or a Resume
 * replaced it and, for a Retry, the failure it replaced (plain text). */
function EarlierSessions({ sessions }: { sessions: WorkflowEarlierSession[] }) {
  if (sessions.length === 0) return null
  return (
    <>
      <h3 className="mt-4 font-medium">Earlier sessions</h3>
      <ul className="mt-2 space-y-2">
        {sessions.map((earlier) => (
          <li key={`${earlier.session.source}/${earlier.session.session_id}`}>
            <Link
              to={sessionPath(earlier.session.source, earlier.session.session_id)}
              className="underline"
            >
              Open the session
            </Link>
            <span className="text-neutral-600">
              {` · replaced by ${earlier.replaced_by} ${formatTimestamp(earlier.replaced_at)}`}
            </span>
            {earlier.failure !== null && (
              <p className="mt-1 break-words text-neutral-600">{`Failure: ${earlier.failure}`}</p>
            )}
          </li>
        ))}
      </ul>
    </>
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
