// The `/terminals/{terminalId}` control screen (spec #72): a header
// (project link, Source, working directory, state, Close), the Source's own
// interface in xterm on the left and the live Agent graph of the Terminal's
// current session on the right. A Terminal that runs a Workflow step (spec
// #109) adds a banner above them: the link back to the step, the preview of
// the session's last Reply and "Step done". A Terminal the API answers `404`
// for (a stale link after a restart of `serve` or a Close) shows "Terminal
// not found".

import { useMutation, useQuery } from '@tanstack/react-query'
import { Link, useNavigate, useParams } from 'react-router'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import type { TerminalRow } from '../bindings/TerminalRow'
import { StepTerminalBanner } from '../components/StepTerminalBanner'
import { TerminalGraphPane } from '../components/TerminalGraphPane'
import { TerminalView } from '../components/TerminalView'
import { closeTerminal, fetchTerminal, terminalKeys } from '../lib/api'
import { projectPath } from '../lib/format'
import { completeStep } from '../lib/stepDone'
import { sourceLabel, terminalStateLabel } from '../lib/terminal'
import { useLastReply } from '../lib/useLastReply'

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

      {terminal.workflow !== null && <StepBanner terminal={terminal} workflow={terminal.workflow} />}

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

/** The banner of a step's Terminal: it owns the preview's queries and the
 * "Step done" request, so a plain Terminal never runs either. */
function StepBanner({ terminal, workflow }: { terminal: TerminalRow; workflow: SessionWorkflow }) {
  const navigate = useNavigate()
  const preview = useLastReply(terminal.source, terminal.current_session)
  const done = useMutation({
    mutationFn: () =>
      completeStep({ workflowId: workflow.id, stepId: workflow.step_id }, (path) => navigate(path)),
  })

  let error: string | null = null
  if (done.data?.ok === false) error = done.data.message
  else if (done.isError) error = 'Could not end the step. Try again.'

  return (
    <StepTerminalBanner
      workflow={workflow}
      preview={preview}
      pending={done.isPending}
      error={error}
      onDone={() => done.mutate()}
    />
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
