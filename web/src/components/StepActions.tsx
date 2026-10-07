// The actions on a step's or an item's Terminal in the Workflow page's panel
// (milestone 6b, spec #109): which ones it offers comes from its own row
// alone, the step's or, for a repeated step, the item's (spec #138): "Open
// terminal" when its Terminal runs, "Reopen terminal" and "Step done" when it
// waits for the user, "Take over" and "Retry" when the server says they can
// be (spec #123). "Step done" comes with the collapsible preview of the
// session's deliverable as the server computed it. The requests and the
// preview's query belong to the page around it; the server's message for a
// refusal is shown next to the buttons.

import { Link } from 'react-router'
import { terminalPath } from '../lib/format'
import type { OwnUnit } from '../lib/stepActions'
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
  unit,
  preview,
  pending,
  error,
  onDone,
  onReopen,
  onTakeOver,
  onRetry,
}: StepActionsProps & { unit: OwnUnit }) {
  const waitingForUser = unit.waiting_for === 'user'
  // An exited Terminal shows a dead screen: "Reopen terminal" replaces it.
  const running = unit.terminal?.state === 'running' ? unit.terminal : null
  const reopenable = waitingForUser && running === null
  if (running === null && !unit.can_take_over && !unit.can_retry && !waitingForUser) return null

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
        {unit.can_retry && (
          <button type="button" disabled={pending} onClick={onRetry} className={BUTTON}>
            Retry
          </button>
        )}
        {unit.can_take_over && (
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
