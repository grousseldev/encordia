// The project page's "New session" form (spec #72, ADR 0004): Source, model
// (free text, with the models the Archive already saw for that Source as
// suggestions), working directory (the project root, one of its worktrees or
// a new Session worktree, ADR 0029, never a free path) and an optional
// Session name. The request itself belongs to the page around it
// (`ProjectPage`); the server's message for a launch it refused is shown
// under the form.

import { useState, type FormEvent } from 'react'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { SessionRow } from '../bindings/SessionRow'
import type { Worktree } from '../bindings/Worktree'
import type { LaunchBody } from '../lib/api'
import {
  newSessionRequest,
  NEW_SESSION_WORKTREE,
  sessionWorktreeChoice,
} from '../lib/sessionWorktree'
import { modelSuggestions, TERMINAL_SOURCES, type TerminalSource } from '../lib/terminal'
import { CwdSelect } from './CwdSelect'

/** What the user chose: the launch body minus the project, which the page
 * knows. */
export type NewSession = LaunchBody

export interface NewSessionFormProps {
  /** The project's root: the default working directory. */
  root: string
  worktrees: Worktree[]
  /** The Repository status of the project's directories (`statuses`, root
   * first, `null` until read) or why it could not be read: where a new
   * Session worktree starts, or why it is not offered. */
  repository: { statuses: RepositoryStatus[] | null; error: string | null }
  /** Every archived session, the source of the model suggestions. */
  sessions: Pick<SessionRow, 'source' | 'main_agent_model' | 'main_agent_provider'>[]
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (session: NewSession) => void
  onCancel: () => void
}

const FIELD = 'rounded border border-neutral-300 px-2 py-1 text-sm'

/** The form a Source expects its model in, when it is not just an id:
 * OpenCode takes `provider/model`. Nothing for the other Sources. */
export function ModelHint({ source }: { source: TerminalSource }) {
  if (source !== 'opencode') return null
  return <span className="text-xs text-neutral-500">provider/model</span>
}

export function NewSessionForm({
  root,
  worktrees,
  sessions,
  repository,
  error,
  pending,
  onSubmit,
  onCancel,
}: NewSessionFormProps) {
  const [source, setSource] = useState<TerminalSource>(TERMINAL_SOURCES[0].value)
  const [model, setModel] = useState('')
  const [cwd, setCwd] = useState(root)
  const [name, setName] = useState('')
  const [worktreeName, setWorktreeName] = useState('')
  const choice = sessionWorktreeChoice(repository.statuses, repository.error)
  // A choice that became unavailable (a refetch) is no longer the one made.
  const place = cwd === NEW_SESSION_WORKTREE && !choice.available ? root : cwd

  function submit(event: FormEvent) {
    event.preventDefault()
    onSubmit(newSessionRequest({ source, model, name, place, worktreeName }))
  }

  return (
    <form onSubmit={submit} className="mt-4 rounded border border-neutral-200 p-4">
      <div className="flex flex-wrap items-end gap-4">
        <label className="flex flex-col gap-1 text-sm">
          Source
          <select
            value={source}
            onChange={(event) => setSource(event.target.value as TerminalSource)}
            className={FIELD}
          >
            {TERMINAL_SOURCES.map((entry) => (
              <option key={entry.value} value={entry.value}>
                {entry.label}
              </option>
            ))}
          </select>
        </label>
        <label className="flex flex-col gap-1 text-sm">
          <span className="flex items-baseline gap-2">
            Model
            <ModelHint source={source} />
          </span>
          <input
            type="text"
            value={model}
            onChange={(event) => setModel(event.target.value)}
            list="new-session-models"
            placeholder="Source's default"
            aria-label="Model"
            className={FIELD}
          />
          <datalist id="new-session-models">
            {modelSuggestions(sessions, source).map((suggestion) => (
              <option key={suggestion} value={suggestion} />
            ))}
          </datalist>
        </label>
        <label className="flex flex-col gap-1 text-sm">
          Working directory
          <CwdSelect
            root={root}
            worktrees={worktrees}
            value={place}
            onChange={setCwd}
            className={FIELD}
          >
            <option value={NEW_SESSION_WORKTREE} disabled={!choice.available}>
              {choice.available
                ? `New Session worktree (from ${choice.ref})`
                : 'New Session worktree (unavailable)'}
            </option>
          </CwdSelect>
        </label>
        {place === NEW_SESSION_WORKTREE && (
          <label className="flex flex-col gap-1 text-sm">
            Worktree name
            <input
              type="text"
              value={worktreeName}
              onChange={(event) => setWorktreeName(event.target.value)}
              placeholder="optional"
              aria-label="Worktree name"
              className={FIELD}
            />
          </label>
        )}
        <label className="flex flex-col gap-1 text-sm">
          Session name
          <input
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="optional"
            aria-label="Session name"
            className={FIELD}
          />
        </label>
      </div>
      {!choice.available && (
        <p className="mt-2 text-xs text-neutral-500">{`New Session worktree: ${choice.reason}`}</p>
      )}
      <div className="mt-4 flex gap-2">
        <button
          type="submit"
          disabled={pending}
          className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
        >
          Start
        </button>
        <button
          type="button"
          onClick={onCancel}
          className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
        >
          Cancel
        </button>
      </div>
      {error !== null && (
        <p role="alert" className="mt-2 text-sm text-red-600">
          {error}
        </p>
      )}
    </form>
  )
}
