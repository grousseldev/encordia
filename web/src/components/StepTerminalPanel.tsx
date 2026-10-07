// The step section of a step's Terminal control screen (milestone 6b, spec
// #109), at the top of its side panel: "Workflow <name> · step <id>[ ·
// item <item>]" (spec #123) linking back to the step (or item) on the
// Workflow page, the session's deliverable as the server computed it, shown
// in full (what "Step done" would hand on) and the "Step done" button. The request and the preview's query belong to the page around it
// (`TerminalPage`); the server's message for a refusal is shown under the
// button. The button is not guarded against a click while the agent is
// mid-turn (ADR 0009), nor by the preview: the server is the only judge of
// the deliverable (ADR 0012) and its refusal is shown under the button.

import { Link } from 'react-router'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { workflowLabel, workflowStepPath } from '../lib/format'
import type { DeliverablePreview } from '../lib/useDeliverablePreview'
import { MarkdownText } from './MarkdownText'

export interface StepTerminalPanelProps {
  workflow: SessionWorkflow
  preview: DeliverablePreview
  /** "Step done" is on its way. */
  pending: boolean
  /** The server's message for the last "Step done" it refused, if any. */
  error: string | null
  onDone: () => void
}

export function StepTerminalPanel({
  workflow,
  preview,
  pending,
  error,
  onDone,
}: StepTerminalPanelProps) {
  return (
    <section className="flex min-h-0 flex-1 flex-col border-b border-neutral-200 bg-violet-50 px-4 py-3 text-sm">
      <Link
        to={workflowStepPath(workflow.id, workflow.step_id, workflow.item_id)}
        className="shrink-0 truncate font-medium underline"
      >
        {workflowLabel(workflow)}
      </Link>
      <h2 className="mt-3 shrink-0 font-medium">Deliverable</h2>
      <div className="min-h-0 flex-1 overflow-auto">
        <DeliverableText preview={preview} />
      </div>
      <button
        type="button"
        disabled={pending}
        onClick={onDone}
        className="mt-3 shrink-0 self-start rounded border border-neutral-300 bg-white px-3 py-1 hover:bg-neutral-50 disabled:opacity-50"
      >
        Step done
      </button>
      {error !== null && (
        <p role="alert" className="mt-2 shrink-0 break-words text-red-600">
          {error}
        </p>
      )}
    </section>
  )
}

/** The session's deliverable as the server computed it, rendered as
 * Markdown; without one, a hint on how to get it. */
export function DeliverableText({ preview }: { preview: DeliverablePreview }) {
  if (preview.status === 'loading') return <p className="mt-1 text-neutral-500">Loading…</p>
  if (preview.status === 'error') {
    return <p className="mt-1 text-red-600">Could not read the session's deliverable.</p>
  }
  if (preview.deliverable === null) {
    return (
      <div className="mt-1 text-neutral-500">
        <p>No deliverable yet.</p>
        <p>Ask the agent for its deliverable.</p>
      </div>
    )
  }
  return (
    <MarkdownText
      text={preview.deliverable}
      className="mt-1 rounded border border-neutral-200 bg-white p-2"
    />
  )
}
