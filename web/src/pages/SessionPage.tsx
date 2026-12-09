// The `/sessions/{source}/{sessionId}` route: the session's Agent graph
// (spec #46) with the side panel (spec #49): an agent's full detail when
// `?agent=<id>` selects a node, else the session summary; its "Diff" tab
// (`?tab=diff`, spec #298) shows the Directory diff. Part b (spec #72)
// adds the session's Resume, which opens the control screen of its Terminal.

import { useMutation, useQuery } from '@tanstack/react-query'
import { useCallback } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { LaunchedMark } from '../components/LaunchedMark'
import { SessionGraphView } from '../components/SessionGraphView'
import { SessionResume } from '../components/SessionResume'
import { TriggerCheckBadge } from '../components/TriggerCheckBadge'
import { WorkflowBadge } from '../components/WorkflowBadge'
import { fetchTerminals, resumeTerminal, terminalKeys } from '../lib/api'
import { formatProject, projectPath, terminalPath } from '../lib/format'
import { sessionTitleParts } from '../lib/pageTitle'
import { sessionPanelTab } from '../lib/sessionPanelTab'
import { sourceLabel, type TerminalSource } from '../lib/terminal'
import { useSessionDetail } from '../lib/useSessionDetail'
import { useTabParam } from '../lib/useTabParam'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function SessionPage() {
  const { source, sessionId } = useParams<{
    source: string
    sessionId: string
  }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedAgentId = searchParams.get('agent')
  const [tab, selectTab] = useTabParam(sessionPanelTab, 'details')

  const { data } = useSessionDetail(source, sessionId)
  const navigate = useNavigate()

  // A session with no project has no working directory to resume in and no
  // Terminal to list.
  const projectId = data?.found ? (data.detail.project?.id ?? null) : null
  const terminals = useQuery({
    queryKey: terminalKeys.list(projectId ?? 0),
    queryFn: () => fetchTerminals(projectId ?? 0),
    enabled: projectId !== null,
  })

  const resume = useMutation({
    mutationFn: resumeTerminal,
    onSuccess: (result) => {
      if (result.ok) navigate(terminalPath(result.terminalId))
    },
  })

  const selectAgent = useCallback(
    (agentId: string | null) => {
      setSearchParams(
        (previous) => {
          const next = new URLSearchParams(previous)
          if (agentId) {
            next.set('agent', agentId)
            // An agent's detail is on the Details tab.
            next.delete('tab')
          } else {
            next.delete('agent')
          }
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams],
  )

  useDocumentTitle(
    data?.found && sessionId !== undefined
      ? sessionTitleParts(data.detail.name, data.detail.workflow, sessionId)
      : [],
  )

  if (data && !data.found) {
    return (
      <main className="mx-auto max-w-7xl p-8">
        <h1 className="text-2xl font-semibold">Session not found</h1>
        <p className="mt-2 text-muted">
          No session {sessionId} under source {source}.
        </p>
        <p className="mt-4">
          <Link to="/sessions" className="underline">
            Back to the session list
          </Link>
        </p>
      </main>
    )
  }

  // Back to where the session belongs: its project page. Until the session
  // has loaded, its project is not known yet: the flat list stands in.
  const backLink = data?.found
    ? {
        to: projectPath(data.detail.project?.id ?? null),
        label: `← ${formatProject(data.detail.project?.root ?? null)}`,
      }
    : { to: '/sessions', label: '← Sessions' }

  let resumeError: string | null = null
  if (resume.data?.ok === false) resumeError = resume.data.message
  else if (resume.isError) resumeError = 'Could not resume the session. Try again.'

  return (
    <div className="flex h-full flex-col">
      <header className="flex shrink-0 flex-wrap items-center gap-4 border-b border-border px-4 py-2">
        <Link to={backLink.to} className="text-sm underline">
          {backLink.label}
        </Link>
        <span className="text-sm text-muted">
          {source === undefined ? '' : sourceLabel(source)} / {sessionId}
        </span>
        {data?.found && (
          <span className="text-sm">
            <LaunchedMark launched={data.detail.launched} name={data.detail.name} />
            <WorkflowBadge workflow={data.detail.workflow} />
            <TriggerCheckBadge check={data.detail.trigger_check} />
          </span>
        )}
        {data?.found && source !== undefined && sessionId !== undefined && (
          <div className="ml-auto">
            <SessionResume
              hasProject={data.detail.project !== null}
              source={source}
              sessionId={sessionId}
              terminals={terminals.data ?? []}
              error={resumeError}
              pending={resume.isPending}
              onSubmit={(choice) =>
                resume.mutate({
                  source: source as TerminalSource,
                  sessionId,
                  ...choice,
                })
              }
              onReset={() => resume.reset()}
            />
          </div>
        )}
      </header>

      {source !== undefined && sessionId !== undefined && (
        <SessionGraphView
          source={source}
          sessionId={sessionId}
          selectedAgentId={selectedAgentId}
          onSelectAgent={selectAgent}
          detailOpen
          tab={tab}
          onSelectTab={selectTab}
        />
      )}
    </div>
  )
}
