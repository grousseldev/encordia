// The template page's "Run" form (milestone 6, spec #97): an optional
// Workflow name (its placeholder shows the name the server generates when it
// is left empty) and the working directory, the project root or one of its
// worktrees, never a free path, as the "New session" form offers. The
// request itself belongs to the page around it (`TemplatePage`); the
// server's refusal, a plain-text message that can span several lines (an
// invalid template lists its errors), is shown under the form.

import { useState, type FormEvent } from 'react'
import type { Worktree } from '../bindings/Worktree'
import { defaultWorkflowName } from '../lib/format'

/** What the user chose: the launch body minus the template and the
 * project, which the page knows. */
export interface WorkflowRun {
  name?: string
  cwd: string
}

export interface RunWorkflowFormProps {
  templateName: string
  /** The project's root: the default working directory. */
  root: string
  worktrees: Worktree[]
  /** The time the placeholder's generated name is computed from. */
  now?: Date
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (run: WorkflowRun) => void
  onCancel: () => void
}

const FIELD = 'rounded border border-neutral-300 px-2 py-1 text-sm'

export function RunWorkflowForm({
  templateName,
  root,
  worktrees,
  now,
  error,
  pending,
  onSubmit,
  onCancel,
}: RunWorkflowFormProps) {
  const [cwd, setCwd] = useState(root)
  const [name, setName] = useState('')

  function submit(event: FormEvent) {
    event.preventDefault()
    const run: WorkflowRun = { cwd }
    if (name.trim() !== '') run.name = name.trim()
    onSubmit(run)
  }

  return (
    <form onSubmit={submit} className="border-b border-neutral-200 px-4 py-3">
      <div className="flex flex-wrap items-end gap-4">
        <label className="flex flex-col gap-1 text-sm">
          Name
          <input
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={defaultWorkflowName(templateName, now ?? new Date())}
            aria-label="Workflow name"
            className={`${FIELD} w-72`}
          />
        </label>
        <label className="flex flex-col gap-1 text-sm">
          Working directory
          <select value={cwd} onChange={(event) => setCwd(event.target.value)} className={FIELD}>
            <option value={root}>{`${root} (project root)`}</option>
            {worktrees.map((worktree) => (
              <option key={worktree.path} value={worktree.path}>
                {`${worktree.path} (worktree ${worktree.name})`}
              </option>
            ))}
          </select>
        </label>
        <div className="flex gap-2">
          <button
            type="submit"
            disabled={pending}
            className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
          >
            Run
          </button>
          <button
            type="button"
            onClick={onCancel}
            className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
          >
            Cancel
          </button>
        </div>
      </div>
      {error !== null && (
        <pre role="alert" className="mt-2 whitespace-pre-wrap text-sm text-red-600">
          {error}
        </pre>
      )}
    </form>
  )
}
