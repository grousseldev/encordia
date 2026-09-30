// The `/terminals/{terminalId}` control screen (spec #72): a header
// (project link, Source, working directory, state, Close), the Source's own
// interface in xterm on the left and the live Agent graph of the Terminal's
// current session on the right. A Terminal the API answers `404` for (a
// stale link after a restart of `serve` or a Close) shows "Terminal not
// found".

import { useMutation, useQuery } from '@tanstack/react-query'
import { Link, useNavigate, useParams } from 'react-router'
import { TerminalGraphPane } from '../components/TerminalGraphPane'
import { TerminalView } from '../components/TerminalView'
import { closeTerminal, fetchTerminal, terminalKeys } from '../lib/api'
import { projectPath } from '../lib/format'
import { sourceLabel, terminalStateLabel } from '../lib/terminal'

export function TerminalPage() {
  const { terminalId = '' } = useParams<{ terminalId: string }>()
  const navigate = useNavigate()

  const { data, isPending, isError } = useQuery({
    queryKey: terminalKeys.detail(terminalId),
    queryFn: () => fetchTerminal(terminalId),
  })

  const close = useMutation({
    mutationFn: () => closeTerminal(terminalId),
    onSuccess: () => {
      if (data?.found) navigate(projectPath(data.terminal.project_id))
    },
  })

  if (isPending) {
    return <p className="p-8 text-neutral-500">Loading terminal…</p>
  }
  if (isError) {
    return <p className="p-8 text-red-600">Could not load this terminal. Retrying…</p>
  }
  if (!data.found) {
    return <TerminalNotFound />
  }

  const { terminal } = data
  return (
    <div className="flex h-full flex-col">
      <header className="flex shrink-0 items-center gap-4 border-b border-neutral-200 px-4 py-2">
        <Link to={projectPath(terminal.project_id)} className="text-sm underline">
          ← Project
        </Link>
        <span className="text-sm">{sourceLabel(terminal.source)}</span>
        <span className="min-w-0 truncate text-sm text-neutral-500" title={terminal.cwd}>
          {terminal.cwd}
        </span>
        <span className="text-sm font-medium">{terminalStateLabel(terminal)}</span>
        {close.isError && <span className="text-sm text-red-600">Could not close. Try again.</span>}
        <button
          type="button"
          disabled={close.isPending}
          onClick={() => close.mutate()}
          className="ml-auto shrink-0 rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
        >
          Close
        </button>
      </header>

      <div className="flex min-h-0 flex-1">
        <div className="min-h-0 min-w-0 flex-1 bg-black p-2">
          <TerminalView terminalId={terminal.id} />
        </div>
        <div className="flex min-h-0 w-[45%] min-w-0 shrink-0 border-l border-neutral-200">
          <TerminalGraphPane
            source={terminal.source}
            currentSession={terminal.current_session}
            previousSessions={terminal.previous_sessions}
          />
        </div>
      </div>
    </div>
  )
}

/** A Terminal id the API answered `404` for: a stale link, told apart from
 * a load failure. */
function TerminalNotFound() {
  return (
    <main className="mx-auto max-w-3xl p-8">
      <h1 className="text-2xl font-semibold">Terminal not found</h1>
      <p className="mt-2 text-neutral-500">
        This terminal is gone: it was closed, or vibetrace restarted.
      </p>
      <p className="mt-4">
        <Link to="/" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
