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

const BUTTON = 'px-3 py-1 text-sm disabled:opacity-50'

export function StepGate({ pending, error, onApprove, onRefuse }: StepGateProps) {
  const [comment, setComment] = useState('')
  const refusable = comment.trim() !== ''

  function refuse(event: FormEvent) {
    event.preventDefault()
    if (refusable) onRefuse(comment.trim())
  }

  return (
    <section className="mt-4 border-t border-border pt-3">
      <h3 className="font-display font-medium">Gate</h3>
      <p className="mt-1 text-muted">The steps that need this one wait for your decision.</p>
      <button
        type="button"
        onClick={onApprove}
        disabled={pending}
        className={`btn-primary mt-2 ${BUTTON}`}
      >
        Approve
      </button>
      <form onSubmit={refuse} className="mt-3 flex flex-col gap-2">
        <textarea
          value={comment}
          onChange={(event) => setComment(event.target.value)}
          aria-label="Refusal comment"
          placeholder="What should the session change?"
          rows={4}
          className="field px-2 py-1 text-sm"
        />
        <button
          type="submit"
          disabled={pending || !refusable}
          className={`btn-secondary self-start ${BUTTON}`}
        >
          Refuse with a comment
        </button>
      </form>
      {error !== null && (
        <p role="alert" className="mt-2 break-words text-error">
          {error}
        </p>
      )}
    </section>
  )
}
