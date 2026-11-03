// The `/terminals/{terminalId}` control screen (spec #72): a header
// (project link, Source, working directory, state, Close), the Source's own
// interface in xterm on the left and a side panel on the right: the link to
// the current session's page (where its Agent graph lives) and the previous
// sessions, then tabs (`?tab=`): on a Terminal that runs a Workflow step
// (spec #109), "Step" first and by default (the link back to the step, the
// session's deliverable in full as the server computes it, and "Step
// done"), then the current session's live "Usage" (the default otherwise)
// and its "Diff", the Directory diff (spec #298), each with the panel's
// whole height; on a Terminal that runs a step, Diff opens on the unit's
// Step diff behind a Step · Branch · Uncommitted switch (spec #364). The
// panel's width is the user's to change (`ResizablePanel`, spec #189). A Terminal the API answers `404` for (a
// stale link after a restart of `serve` or a Close) shows "Terminal not
// found".

import { useMutation, useQuery } from '@tanstack/react-query'
import { Link, useNavigate, useParams } from 'react-router'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import type { TerminalRow } from '../bindings/TerminalRow'
import { ResizablePanel } from '../components/ResizablePanel'
import { TerminalSessionPanel } from '../components/TerminalSessionPanel'
import { StepTerminalPanel } from '../components/StepTerminalPanel'
import { TerminalSessions } from '../components/TerminalSessions'
import { TerminalView } from '../components/TerminalView'
import { closeTerminal, fetchTerminal, terminalKeys } from '../lib/api'
import { projectPath } from '../lib/format'
import { completeStep } from '../lib/stepDone'
import { sourceLabel, terminalStateLabel } from '../lib/terminal'
import { terminalPanelTab } from '../lib/terminalPanelTab'
import { useDeliverablePreview } from '../lib/useDeliverablePreview'
import { useTabParam } from '../lib/useTabParam'

export function TerminalPage() {
  const { terminalId = '' } = useParams<{ terminalId: string }>()
  const navigate = useNavigate()

  const { data, isPending, isError } = useQuery({
    queryKey: terminalKeys.detail(terminalId),
    queryFn: () => fetchTerminal(terminalId),
  })
  // A step's Terminal opens on its Step tab, any other on Usage.
  const hasStep = data?.found === true && data.terminal.workflow !== null
  const [tab, selectTab] = useTabParam(
    (param) => terminalPanelTab(param, hasStep),
    hasStep ? 'step' : 'usage',
  )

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
        <ResizablePanel
          kind="terminal"
          defaultClassName="w-[30%] min-w-72"
          minWidth={288}
          className="flex min-h-0 flex-col border-l border-neutral-200"
        >
          <TerminalSessions
            source={terminal.source}
            currentSession={terminal.current_session}
            previousSessions={terminal.previous_sessions}
          />
          <TerminalSessionPanel
            source={terminal.source}
            sessionId={terminal.current_session}
            running={terminal.state === 'running'}
            tab={tab}
            onSelectTab={selectTab}
            terminalId={terminal.id}
            workflow={terminal.workflow}
            step={
              terminal.workflow === null ? null : (
                <StepSection terminal={terminal} workflow={terminal.workflow} />
              )
            }
          />
        </ResizablePanel>
      </div>
    </div>
  )
}

/** The step section of a step's Terminal: it owns the preview's queries and
 * the "Step done" request, so a plain Terminal never runs either. */
function StepSection({ terminal, workflow }: { terminal: TerminalRow; workflow: SessionWorkflow }) {
  const navigate = useNavigate()
  const preview = useDeliverablePreview(terminal.source, terminal.current_session)
  const done = useMutation({
    mutationFn: () =>
      completeStep(
        { workflowId: workflow.id, stepId: workflow.step_id, itemId: workflow.item_id },
        (path) => navigate(path),
      ),
  })

  let error: string | null = null
  if (done.data?.ok === false) error = done.data.message
  else if (done.isError) error = 'Could not end the step. Try again.'

  return (
    <StepTerminalPanel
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
        <Link to="/projects" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
