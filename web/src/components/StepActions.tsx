// The actions on a step's Terminal in the Workflow page's panel (milestone
// 6b, spec #109): which ones the step offers comes from its row alone ("Open
// terminal" when its Terminal runs, "Reopen terminal" and "Step done" when it
// waits for the user, "Take over" and "Retry" when the server says they can
// be, spec #123). "Step done" comes with the collapsible preview of the
// session's deliverable as the server computed it. The requests
// and the preview's query belong to the page around it; the server's message
// for a refusal is shown next to the buttons.

import { Link } from 'react-router'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { terminalPath } from '../lib/format'
import type { DeliverablePreview } from '../lib/useDeliverablePreview'
import { DeliverableText } from './StepTerminalPanel'

export interface StepActionsProps {
  /** The session's deliverable; read only for a step waiting for the user. */
  preview: DeliverablePreview
  /** A request is on its way. */
  pending: boolean
  /** The server's message for the last request it refused, if any. */
  error: string | null
  onDone: () => void
  onReopen: () => void
  onTakeOver: () => void
  onRetry: () => void
}

const BUTTON =
  'rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50'

export function StepActions({
  row,
  preview,
  pending,
  error,
  onDone,
  onReopen,
  onTakeOver,
  onRetry,
}: StepActionsProps & { row: WorkflowStepRow }) {
  const waitingForUser = row.waiting_for === 'user'
  // An exited Terminal shows a dead screen: "Reopen terminal" replaces it.
  const running = row.terminal?.state === 'running' ? row.terminal : null
  const reopenable = waitingForUser && running === null
  if (running === null && !row.can_take_over && !row.can_retry && !waitingForUser) return null

  return (
    <section className="mt-4 border-t border-neutral-200 pt-3">
      <h3 className="font-medium">Terminal</h3>
      {waitingForUser && (
        <details className="mt-2">
          <summary className="cursor-pointer text-neutral-600">Deliverable</summary>
          <DeliverableText preview={preview} />
        </details>
      )}
      <div className="mt-2 flex flex-wrap gap-2">
        {running !== null && (
          <Link to={terminalPath(running.id)} className={BUTTON}>
            Open terminal
          </Link>
        )}
        {reopenable && (
          <button type="button" disabled={pending} onClick={onReopen} className={BUTTON}>
            Reopen terminal
          </button>
        )}
        {row.can_retry && (
          <button type="button" disabled={pending} onClick={onRetry} className={BUTTON}>
            Retry
          </button>
        )}
        {row.can_take_over && (
          <button type="button" disabled={pending} onClick={onTakeOver} className={BUTTON}>
            Take over
          </button>
        )}
        {waitingForUser && (
          <button type="button" disabled={pending} onClick={onDone} className={BUTTON}>
            Step done
          </button>
        )}
      </div>
      {error !== null && (
        <p role="alert" className="mt-2 break-words text-red-600">
          {error}
        </p>
      )}
    </section>
  )
}
