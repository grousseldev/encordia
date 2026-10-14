// The session page's "Resume" control (spec #72, ADR 0004): a button opening
// a small form (optional model, optional Session name; an empty name keeps
// the session's existing one) that picks the session up again in a
// Terminal. When one of the session's project's Terminals runs it, a link to
// that Terminal replaces the button; a session with no project (so no
// working directory) has neither, nor has a session of a Source whose resume
// `serve` does not offer yet (OpenCode). The request and the list of Terminals
// belong to the page around it (`SessionPage`); the server's message for a
// resume it refused is shown under the form.

import { useState, type FormEvent } from 'react'
import { Link } from 'react-router'
import type { TerminalRow } from '../bindings/TerminalRow'
import { terminalPath } from '../lib/format'
import { canResumeSource, runningTerminalFor } from '../lib/terminal'

/** What the user chose: the resume body minus the session, which the page
 * knows. */
export interface ResumeChoice {
  model?: string
  name?: string
}

export interface SessionResumeProps {
  /** The session has a project, hence a recorded working directory. */
  hasProject: boolean
  source: string
  sessionId: string
  /** The session's project's Terminals. */
  terminals: TerminalRow[]
  /** The server's message for the last resume it refused, if any. */
  error: string | null
  /** A resume is on its way. */
  pending: boolean
  onSubmit: (choice: ResumeChoice) => void
  /** Forgets the last error: the form was closed. */
  onReset: () => void
}

const FIELD = 'rounded border border-neutral-300 px-2 py-1 text-sm'
const BUTTON = 'rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50'

export function SessionResume({
  hasProject,
  source,
  sessionId,
  terminals,
  error,
  pending,
  onSubmit,
  onReset,
}: SessionResumeProps) {
  const [formOpen, setFormOpen] = useState(false)
  const [model, setModel] = useState('')
  const [name, setName] = useState('')

  if (!hasProject || !canResumeSource(source)) return null

  const running = runningTerminalFor(terminals, source, sessionId)
  if (running !== undefined) {
    return (
      <Link to={terminalPath(running.id)} className={BUTTON}>
        Open terminal
      </Link>
    )
  }

  function submit(event: FormEvent) {
    event.preventDefault()
    const choice: ResumeChoice = {}
    if (model.trim() !== '') choice.model = model.trim()
    if (name.trim() !== '') choice.name = name.trim()
    onSubmit(choice)
  }

  function closeForm() {
    onReset()
    setFormOpen(false)
  }

  if (!formOpen) {
    return (
      <button type="button" onClick={() => setFormOpen(true)} className={BUTTON}>
        Resume
      </button>
    )
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-2 rounded border border-neutral-200 p-3">
      <div className="flex flex-wrap items-end gap-4">
        <label className="flex flex-col gap-1 text-sm">
          Model
          <input
            type="text"
            value={model}
            onChange={(event) => setModel(event.target.value)}
            placeholder="optional"
            aria-label="Model"
            className={FIELD}
          />
        </label>
        <label className="flex flex-col gap-1 text-sm">
          Session name
          <input
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="keep the current one"
            aria-label="Session name"
            className={FIELD}
          />
        </label>
        <button type="submit" disabled={pending} className={`${BUTTON} disabled:opacity-50`}>
          Resume
        </button>
        <button type="button" onClick={closeForm} className={BUTTON}>
          Cancel
        </button>
      </div>
      {error !== null && (
        <p role="alert" className="text-sm text-red-600">
          {error}
        </p>
      )}
    </form>
  )
}
