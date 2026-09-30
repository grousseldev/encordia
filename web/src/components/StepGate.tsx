// The gate of a `waiting` step on the Workflow page (milestone 6, spec #97):
// the user read the deliverable above and approves it, or refuses it with a
// comment the step's session is resumed with. Refusing needs a comment that
// is not blank. The requests belong to the page around it (`WorkflowPage`);
// the server's message for a decision it refused (the step is no longer
// waiting, say) is shown under the buttons.

import { useState, type FormEvent } from 'react'

export interface StepGateProps {
  /** A decision is on its way. */
  pending: boolean
  /** The server's message for the last decision it refused, if any. */
  error: string | null
  onApprove: () => void
  /** The comment, trimmed. */
  onRefuse: (comment: string) => void
}

const BUTTON =
  'rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50'

export function StepGate({ pending, error, onApprove, onRefuse }: StepGateProps) {
  const [comment, setComment] = useState('')
  const refusable = comment.trim() !== ''

  function refuse(event: FormEvent) {
    event.preventDefault()
    if (refusable) onRefuse(comment.trim())
  }

  return (
    <section className="mt-4 border-t border-neutral-200 pt-3">
      <h3 className="font-medium">Gate</h3>
      <p className="mt-1 text-neutral-500">The steps that need this one wait for your decision.</p>
      <button type="button" onClick={onApprove} disabled={pending} className={`mt-2 ${BUTTON}`}>
        Approve
      </button>
      <form onSubmit={refuse} className="mt-3 flex flex-col gap-2">
        <textarea
          value={comment}
          onChange={(event) => setComment(event.target.value)}
          aria-label="Refusal comment"
          placeholder="What should the session change?"
          rows={4}
          className="rounded border border-neutral-300 px-2 py-1 text-sm"
        />
        <button type="submit" disabled={pending || !refusable} className={`self-start ${BUTTON}`}>
          Refuse with a comment
        </button>
      </form>
      {error !== null && (
        <p role="alert" className="mt-2 break-words text-red-600">
          {error}
        </p>
      )}
    </section>
  )
}
