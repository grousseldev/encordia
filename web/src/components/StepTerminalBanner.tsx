// The bar above a step's Terminal (milestone 6b, spec #109): "Workflow <name>
// · step <id>" linking back to the step on the Workflow page, a collapsible
// preview of the session's last Reply (what "Step done" would take as the
// deliverable) and the "Step done" button. The request and the preview's
// query belong to the page around it (`TerminalPage`); the server's message
// for a refusal is shown next to the button. The button is not guarded
// against a click while the agent is mid-turn (ADR 0009): the preview is
// the guard.

import { Link } from 'react-router'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { workflowStepPath } from '../lib/format'
import type { LastReply } from '../lib/useLastReply'

export interface StepTerminalBannerProps {
  workflow: SessionWorkflow
  preview: LastReply
  /** "Step done" is on its way. */
  pending: boolean
  /** The server's message for the last "Step done" it refused, if any. */
  error: string | null
  onDone: () => void
}

export function StepTerminalBanner({
  workflow,
  preview,
  pending,
  error,
  onDone,
}: StepTerminalBannerProps) {
  return (
    <section className="shrink-0 border-b border-neutral-200 bg-violet-50 px-4 py-2 text-sm">
      <div className="flex items-center gap-4">
        <Link
          to={workflowStepPath(workflow.id, workflow.step_id)}
          className="min-w-0 truncate font-medium underline"
        >
          {`Workflow ${workflow.name} · step ${workflow.step_id}`}
        </Link>
        {error !== null && (
          <span role="alert" className="min-w-0 break-words text-red-600">
            {error}
          </span>
        )}
        <button
          type="button"
          disabled={pending}
          onClick={onDone}
          className="ml-auto shrink-0 rounded border border-neutral-300 bg-white px-3 py-1 hover:bg-neutral-50 disabled:opacity-50"
        >
          Step done
        </button>
      </div>
      <details className="mt-1">
        <summary className="cursor-pointer text-neutral-600">Deliverable (last reply)</summary>
        <DeliverableText preview={preview} />
      </details>
    </section>
  )
}

/** The session's last Reply as the deliverable "Step done" would take. */
export function DeliverableText({ preview }: { preview: LastReply }) {
  if (preview.status === 'loading') return <p className="mt-1 text-neutral-500">Loading…</p>
  if (preview.status === 'error') {
    return <p className="mt-1 text-red-600">Could not read the session's last reply.</p>
  }
  if (preview.reply === null) return <p className="mt-1 text-neutral-500">No reply yet.</p>
  return (
    <pre className="mt-1 max-h-60 overflow-auto whitespace-pre-wrap break-words rounded border border-neutral-200 bg-white p-2 font-sans">
      {preview.reply}
    </pre>
  )
}
