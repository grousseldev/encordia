// The project page's "Run" modal: the template page's launch form
// (`RunWorkflowForm`) over the page, for one template of the project. The
// request belongs to the page around it (`ProjectPage`), which opens the
// Workflow's page once it is launched, and which reads the template's steps
// (the form asks each one's input): until they are there, the form waits;
// a template that became invalid shows its errors, one that cannot be read
// says so, in place of the form. It is a `Dialog`: Escape or a click outside
// closes it.

import type { Worktree } from '../bindings/Worktree'
import type { RunTemplate, WorkflowRun } from '../lib/workflowRun'
import type { WorkflowWorktreeReads } from '../lib/workflowWorktree'
import { Dialog } from './Dialog'
import { RunWorkflowForm } from './RunWorkflowForm'
import { TemplateErrors } from './TemplateErrors'

export interface RunWorkflowDialogProps {
  templateName: string
  /** The project's root: the default working directory. */
  root: string
  worktrees: Worktree[]
  /** What the page has read for a new Workflow worktree. */
  worktreeReads: WorkflowWorktreeReads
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
  worktreeReads,
  template,
  error,
  pending,
  onSubmit,
  onClose,
}: RunWorkflowDialogProps) {
  return (
    <Dialog title={`Run ${templateName}`} widthClass="max-w-3xl" onClose={onClose}>
      {template.state === 'loading' && (
        <p className="px-4 py-3 text-sm text-muted">Loading the template…</p>
      )}
      {template.state === 'invalid' && (
        <div className="px-4 py-3">
          <TemplateErrors errors={template.errors} />
        </div>
      )}
      {template.state === 'unavailable' && (
        <p role="alert" className="px-4 py-3 text-sm text-error">
          {template.message}
        </p>
      )}
      {template.state === 'ready' && (
        <RunWorkflowForm
          templateName={templateName}
          root={root}
          worktrees={worktrees}
          inputs={template.inputs}
          steps={template.steps}
          startFrom={template.startFrom}
          worktreeReads={worktreeReads}
          error={error}
          pending={pending}
          onSubmit={onSubmit}
          onCancel={onClose}
        />
      )}
    </Dialog>
  )
}
