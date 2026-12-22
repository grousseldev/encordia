// The `/projects/{projectId}` route (spec #63): a project's summary and
// sessions, with Hide/Unhide. `projectId` is a numeric id or `none` (the
// virtual "No project"); an id the API answers `404` for shows "Project
// not found". Part b (spec #72) adds the launch of a Terminal, which opens
// its control screen, and the project's Terminals with their Close. Spec
// #97 adds the project's Workflows, kept live by `workflow-change`, and the
// "Run" modal of each valid template, which opens the launched Workflow's
// page.

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useNavigate, useParams } from 'react-router'
import { ProjectNotFound, ProjectView } from '../components/ProjectView'
import {
  armTrigger,
  closeTerminal,
  disarmTrigger,
  fetchIncludes,
  fetchProjectDetail,
  fetchProjectIncludes,
  repositoryQuery,
  fetchSessions,
  fetchTemplateDetail,
  fetchTemplates,
  fetchTerminals,
  fetchTriggerDetail,
  fetchTriggerPause,
  fetchTriggers,
  fetchWorkflows,
  launchTerminal,
  launchWorkflow,
  includeKeys,
  projectKeys,
  projectContextQuery,
  projectStatsQuery,
  sessionKeys,
  setProjectHidden,
  startPointsQuery,
  templateKeys,
  terminalKeys,
  setTriggerPause,
  triggerKeys,
  workflowKeys,
} from '../lib/api'
import { projectTab, type ProjectTab } from '../lib/projectTab'
import { useTabParam } from '../lib/useTabParam'
import { armTarget } from '../lib/triggerArming'
import { runTemplate } from '../lib/workflowRun'
import { formatProject, terminalPath, workflowPath } from '../lib/format'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function ProjectPage() {
  const { projectId = '' } = useParams<{ projectId: string }>()
  const queryClient = useQueryClient()
  const navigate = useNavigate()

  const { data, isPending, isError } = useQuery({
    queryKey: projectKeys.detail(projectId),
    queryFn: () => fetchProjectDetail(projectId),
  })

  const hide = useMutation({
    mutationFn: ({ id, hidden }: { id: number; hidden: boolean }) => setProjectHidden(id, hidden),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: projectKeys.all() }),
  })

  // "No project" has no Terminal: no launch, nothing to list.
  const id = data?.found ? data.detail.project.id : null

  const terminals = useQuery({
    queryKey: terminalKeys.list(id ?? 0),
    queryFn: () => fetchTerminals(id ?? 0),
    enabled: id !== null,
  })
  // The project's Repository status, read from git at each request: on its
  // own route, so the page renders before it arrives.
  const repository = useQuery(repositoryQuery(id ?? 0, id !== null))
  // The project's templates, read on demand (no SSE event).
  const templates = useQuery({
    queryKey: templateKeys.list(projectId),
    queryFn: () => fetchTemplates(id ?? 0),
    enabled: id !== null,
  })
  // The project's Includes, read from the Include cache (never a fetch); the
  // "Fetch includes" button is the only way to contact the network.
  const includes = useQuery({
    queryKey: includeKeys.list(id ?? 0),
    queryFn: () => fetchIncludes(id ?? 0),
    enabled: id !== null,
  })
  const fetchIncludesNow = useMutation({
    mutationFn: (projectId: number) => fetchProjectIncludes(projectId),
    onSuccess: (body, projectId) => {
      queryClient.setQueryData(includeKeys.list(projectId), body)
      return queryClient.invalidateQueries({ queryKey: templateKeys.list(String(projectId)) })
    },
  })
  // The template whose "Run" modal is open, and its steps for the modal's
  // input fields, read when it opens (same query as the template page).
  const [runName, setRunName] = useState<string | null>(null)
  // The trigger whose arming dialog is open.
  const [armName, setArmName] = useState<string | null>(null)
  const runDetail = useQuery({
    queryKey: templateKeys.detail(projectId, runName ?? ''),
    queryFn: () => fetchTemplateDetail(projectId, runName ?? ''),
    enabled: runName !== null,
  })
  // The Start points of a new Workflow worktree, read only while a Run modal
  // is open and kept live by `live.ts`.
  const startPoints = useQuery(
    startPointsQuery(id ?? 0, id !== null && (runName !== null || armName !== null)),
  )
  // The project's triggers, read from their files at each request and kept
  // live by `trigger-change` (`live.ts`).
  const triggers = useQuery({
    queryKey: triggerKeys.list(id ?? 0),
    queryFn: () => fetchTriggers(id ?? 0),
    enabled: id !== null,
  })
  // The global Trigger pause, kept live like the list.
  const triggerPause = useQuery({
    queryKey: triggerKeys.pause(),
    queryFn: fetchTriggerPause,
    enabled: id !== null,
  })
  // The open trigger's detail (texts, diff and fingerprint), read when the
  // dialog opens and kept live like the list.
  const armDetail = useQuery({
    queryKey: triggerKeys.detail(id ?? 0, armName ?? ''),
    queryFn: () => fetchTriggerDetail(id ?? 0, armName ?? ''),
    enabled: id !== null && armName !== null,
  })
  // The open trigger's template: its Start ref (`start_from`) replaces the
  // dialog's place choice.
  const armTemplateName = armDetail.data?.template ?? null
  const armTemplate = useQuery({
    queryKey: templateKeys.detail(projectId, armTemplateName ?? ''),
    queryFn: () => fetchTemplateDetail(projectId, armTemplateName ?? ''),
    enabled: armTemplateName !== null,
  })
  // The project's Workflows, kept live by `workflow-change` (`live.ts`).
  const workflows = useQuery({
    queryKey: workflowKeys.list(id ?? 0),
    queryFn: () => fetchWorkflows(id ?? 0),
    enabled: id !== null,
  })
  // The model suggestions of the launch form: the whole Archive's sessions.
  const sessions = useQuery({
    queryKey: sessionKeys.list(),
    queryFn: fetchSessions,
    enabled: id !== null,
  })

  const launch = useMutation({
    mutationFn: launchTerminal,
    onSuccess: (result) => {
      if (result.ok) navigate(terminalPath(result.terminalId))
    },
  })

  const run = useMutation({
    mutationFn: launchWorkflow,
    onSuccess: (result) => {
      if (result.ok) navigate(workflowPath(result.workflowId))
    },
  })

  const arm = useMutation({
    mutationFn: armTrigger,
    onSuccess: (result) => {
      if (id !== null) void queryClient.invalidateQueries({ queryKey: triggerKeys.project(id) })
      if (result.ok) setArmName(null)
    },
  })

  const disarm = useMutation({
    mutationFn: disarmTrigger,
    onSuccess: () => {
      if (id !== null) void queryClient.invalidateQueries({ queryKey: triggerKeys.project(id) })
    },
  })

  const pause = useMutation({
    mutationFn: setTriggerPause,
    onSuccess: (state) => queryClient.setQueryData(triggerKeys.pause(), state),
  })

  const close = useMutation({
    mutationFn: closeTerminal,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: terminalKeys.all() }),
  })

  // The tab outlives a reload: Overview is the default, left out of the URL;
  // "No project" has no Stats tab.
  const [tab, selectTab] = useTabParam<ProjectTab>(
    (param) => projectTab(param, id !== null),
    'overview',
  )
  // The project's cost over time, read only while its tab is on screen and
  // kept live by `live.ts` (a read in flight is neither cancelled nor doubled).
  const stats = useQuery(projectStatsQuery(id ?? 0, id !== null && tab === 'stats'))
  // The Project context, read only while its tab is on screen.
  const context = useQuery(projectContextQuery(id ?? 0, id !== null && tab === 'context'))

  useDocumentTitle([data?.found ? formatProject(data.detail.project.root) : null])

  if (isPending) {
    return <p className="p-8 text-muted">Loading project…</p>
  }
  if (isError) {
    return <p className="p-8 text-error">Could not load this project. Retrying…</p>
  }
  if (!data.found) {
    return <ProjectNotFound projectId={projectId} />
  }

  let launchError: string | null = null
  if (launch.data?.ok === false) launchError = launch.data.message
  else if (launch.isError) launchError = 'Could not start the terminal. Try again.'

  let runError: string | null = null
  if (run.data?.ok === false) runError = run.data.message
  else if (run.isError) runError = 'Could not start the workflow. Try again.'

  let armError: string | null = null
  if (arm.data?.ok === false) armError = arm.data.message
  else if (arm.isError) armError = 'Could not arm the trigger. Try again.'

  return (
    <ProjectView
      detail={data.detail}
      onSetHidden={(hidden) => {
        if (id !== null) hide.mutate({ id, hidden })
      }}
      pending={hide.isPending}
      error={hide.isError ? 'Could not update the project. Try again.' : null}
      sessions={sessions.data ?? []}
      terminals={terminals.data ?? []}
      templates={templates.data ?? null}
      workflows={workflows.data ?? null}
      includes={{
        body: includes.data ?? null,
        error: includes.error ? `Could not read the includes: ${includes.error.message}` : null,
        fetching: fetchIncludesNow.isPending,
        fetchError: fetchIncludesNow.isError ? 'Could not fetch the includes. Try again.' : null,
        onFetch: () => {
          if (id !== null) fetchIncludesNow.mutate(id)
        },
      }}
      launch={{
        error: launchError,
        pending: launch.isPending,
        onSubmit: (session) => {
          if (id !== null) launch.mutate({ ...session, project_id: id })
        },
        onReset: () => launch.reset(),
      }}
      run={{
        open:
          runName === null
            ? null
            : { name: runName, template: runTemplate(runDetail.data, runDetail.isError) },
        startPoints: {
          points: startPoints.data ?? null,
          error: startPoints.error
            ? `Could not read the start points: ${startPoints.error.message}`
            : null,
        },
        error: runError,
        pending: run.isPending,
        onOpen: setRunName,
        onSubmit: (template, choice) => {
          if (id !== null) run.mutate({ projectId: id, template, ...choice })
        },
        onClose: () => {
          run.reset()
          setRunName(null)
        },
      }}
      triggers={{
        triggers: triggers.data ?? null,
        error: triggers.error ? `Could not read the triggers: ${triggers.error.message}` : null,
        actionError: disarm.isError ? 'Could not disarm the trigger. Try again.' : null,
        busy: disarm.isPending,
        pause: {
          state: triggerPause.data ?? null,
          error: pause.isError ? 'Could not change the pause. Try again.' : null,
          busy: pause.isPending,
          onSet: (paused) => pause.mutate(paused),
        },
        onDisarm: (name) => {
          if (id !== null) disarm.mutate({ projectId: id, name })
        },
        arm: {
          open:
            armName === null
              ? null
              : { name: armName, target: armTarget(armDetail.data, armDetail.isError) },
          startFrom: armTemplate.data?.found ? armTemplate.data.detail.start_from : null,
          startPoints: {
            points: startPoints.data ?? null,
            error: startPoints.error
              ? `Could not read the start points: ${startPoints.error.message}`
              : null,
          },
          error: armError,
          pending: arm.isPending,
          onOpen: setArmName,
          onSubmit: (name, request) => {
            if (id !== null) arm.mutate({ projectId: id, name, ...request })
          },
          onClose: () => {
            arm.reset()
            setArmName(null)
          },
        },
      }}
      onCloseTerminal={(terminalId) => close.mutate(terminalId)}
      closingTerminal={close.isPending}
      repository={{
        statuses: repository.data ?? null,
        error: repository.error ? `Could not read the repository: ${repository.error.message}` : null,
        refreshing: repository.isFetching,
        onRefresh: () => {
          void repository.refetch()
        },
      }}
      tab={tab}
      onTab={selectTab}
      stats={{
        stats: stats.data ?? null,
        error: stats.error ? `Could not read the stats: ${stats.error.message}` : null,
      }}
      context={{
        context: context.data ?? null,
        error: context.error ? `Could not read the Project context: ${context.error.message}` : null,
      }}
    />
  )
}
