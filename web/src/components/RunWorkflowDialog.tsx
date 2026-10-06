// The project page's "Run" modal: the template page's launch form
// (`RunWorkflowForm`) over the page, for one template of the project. The
// request belongs to the page around it (`ProjectPage`), which opens the
// Workflow's page once it is launched, and which reads the template's steps
// (the form asks each one's input): until they are there, the form waits;
// a template that became invalid shows its errors, one that cannot be read
// says so, in place of the form. Escape or a click outside closes it.

import { useEffect } from 'react'
import type { Worktree } from '../bindings/Worktree'
import type { RunTemplate, WorkflowRun } from '../lib/workflowRun'
import { RunWorkflowForm } from './RunWorkflowForm'
import { TemplateErrors } from './TemplateErrors'

export interface RunWorkflowDialogProps {
  templateName: string
  /** The project's root: the default working directory. */
  root: string
  worktrees: Worktree[]
  /** The template's steps, or why the form cannot open. */
  template: RunTemplate
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (run: WorkflowRun) => void
  onClose: () => void
}

export function RunWorkflowDialog({
  templateName,
  root,
  worktrees,
  template,
  error,
  pending,
  onSubmit,
  onClose,
}: RunWorkflowDialogProps) {
  useEffect(() => {
    function closeOnEscape(event: KeyboardEvent) {
      if (event.key === 'Escape') onClose()
    }
    document.addEventListener('keydown', closeOnEscape)
    return () => document.removeEventListener('keydown', closeOnEscape)
  }, [onClose])

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/30 pt-24"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="run-workflow-title"
        className="w-full max-w-3xl rounded-md bg-white shadow-lg"
        onClick={(event) => event.stopPropagation()}
      >
        <h2 id="run-workflow-title" className="px-4 pt-3 text-lg font-semibold">
          {`Run ${templateName}`}
        </h2>
        {template.state === 'loading' && (
          <p className="px-4 py-3 text-sm text-neutral-500">Loading the template…</p>
        )}
        {template.state === 'invalid' && (
          <div className="px-4 py-3">
            <TemplateErrors errors={template.errors} />
          </div>
        )}
        {template.state === 'unavailable' && (
          <p role="alert" className="px-4 py-3 text-sm text-red-600">
            {template.message}
          </p>
        )}
        {template.state === 'ready' && (
          <RunWorkflowForm
            templateName={templateName}
            root={root}
            worktrees={worktrees}
            steps={template.steps}
            error={error}
            pending={pending}
            onSubmit={onSubmit}
            onCancel={onClose}
          />
        )}
      </div>
    </div>
  )
}
