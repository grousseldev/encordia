// The project list's "Add project" form (spec #63): an absolute directory
// path, posted to declare a project. The server's message for a path it
// refuses is shown under the field; the request itself belongs to the page
// around it (`ProjectListPage`).

import { useState, type FormEvent } from 'react'

export interface AddProjectFormProps {
  /** The server's message for the last path it refused, if any. */
  error: string | null
  /** A declaration is on its way. */
  pending: boolean
  onSubmit: (path: string) => void
}

export function AddProjectForm({ error, pending, onSubmit }: AddProjectFormProps) {
  const [path, setPath] = useState('')

  function submit(event: FormEvent) {
    event.preventDefault()
    const typed = path.trim()
    if (typed.length > 0) onSubmit(typed)
  }

  return (
    <form onSubmit={submit} className="mt-6">
      <div className="flex gap-2">
        <input
          type="text"
          value={path}
          onChange={(event) => setPath(event.target.value)}
          placeholder="/absolute/path/to/a/directory"
          aria-label="Project directory"
          aria-invalid={error !== null}
          className="min-w-0 flex-1 rounded border border-neutral-300 px-3 py-1 text-sm"
        />
        <button
          type="submit"
          disabled={pending || path.trim().length === 0}
          className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
        >
          Add project
        </button>
      </div>
      {error !== null && (
        <p role="alert" className="mt-1 text-sm text-red-600">
          {error}
        </p>
      )}
    </form>
  )
}
