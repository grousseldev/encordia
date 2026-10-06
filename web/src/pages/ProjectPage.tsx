// The `/projects/{projectId}` route (spec #63): a project's summary and
// sessions, with Hide/Unhide. `projectId` is a numeric id or `none` (the
// virtual "No project"); an id the API answers `404` for shows "Project
// not found". Part b (spec #72) adds the launch of a Terminal, which opens
// its control screen, and the project's Terminals with their Close. Spec
// #97 adds the project's Workflows, kept live by `workflow-change`, and the
// "Run" modal of each valid template, which opens the launched Workflow's
// page.

import { useMutation, useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useParams } from 'react-router'
import type { Step } from '../bindings/Step'
import { ProjectNotFound, ProjectView } from '../components/ProjectView'
import {
  closeTerminal,
  fetchProjectDetail,
  fetchSessions,
  fetchTemplateDetail,
  fetchTemplates,
  fetchTerminals,
  fetchWorkflows,
  launchTerminal,
  launchWorkflow,
  projectKeys,
  sessionKeys,
  setProjectHidden,
  templateKeys,
  terminalKeys,
  workflowKeys,
} from '../lib/api'
import { terminalPath, workflowPath } from '../lib/format'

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
  // The project's templates, read on demand (no SSE event).
  const templates = useQuery({
    queryKey: templateKeys.list(projectId),
    queryFn: () => fetchTemplates(id ?? 0),
    enabled: id !== null,
  })
  // The steps of each valid template, for the "Run" modal's input fields
  // (same query as the template page: a click on "Run" finds them cached).
  const validTemplates = (templates.data ?? []).filter((template) => template.errors.length === 0)
  const templateDetails = useQueries({
    queries: validTemplates.map((template) => ({
      queryKey: templateKeys.detail(projectId, template.name),
      queryFn: () => fetchTemplateDetail(projectId, template.name),
    })),
  })
  const templateSteps: Record<string, Step[]> = {}
  validTemplates.forEach((template, index) => {
    const result = templateDetails[index]?.data
    if (result?.found === true && result.detail.steps !== null) {
      templateSteps[template.name] = result.detail.steps
    }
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

  const close = useMutation({
    mutationFn: closeTerminal,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: terminalKeys.all() }),
  })

  if (isPending) {
    return <p className="p-8 text-neutral-500">Loading project…</p>
  }
  if (isError) {
    return <p className="p-8 text-red-600">Could not load this project. Retrying…</p>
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
      launch={{
        error: launchError,
        pending: launch.isPending,
        onSubmit: (session) => {
          if (id !== null) launch.mutate({ ...session, project_id: id })
        },
        onReset: () => launch.reset(),
      }}
      run={{
        steps: templateSteps,
        error: runError,
        pending: run.isPending,
        onSubmit: (template, choice) => {
          if (id !== null) run.mutate({ projectId: id, template, ...choice })
        },
        onReset: () => run.reset(),
      }}
      onCloseTerminal={(terminalId) => close.mutate(terminalId)}
      closingTerminal={close.isPending}
    />
  )
}
