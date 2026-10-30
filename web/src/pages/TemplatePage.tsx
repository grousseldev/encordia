// The `/projects/{projectId}/templates/{name}` route (milestone 5, spec
// #87): a template's header (project link, name, description, file path in
// the repository), then two tabs (milestone 7c, spec #214, `?tab=`): "Steps"
// (the default), its step graph under an amber notice of the Template
// warnings it has (milestone 6i, spec #314), with a side panel for the step
// `?step=<id>` selects, or, for an invalid template, its error list, and
// "Workflows", the charts of its Workflows (`TemplateWorkflowsTab`, kept
// live by `live.ts`). A `404` shows "template not found". The template is
// read on demand: no live refresh. A valid template has a "Run" button
// (milestone 6, spec #97): its form launches a Workflow and opens its page.

import { useMutation, useQuery } from '@tanstack/react-query'
import { useCallback, useState } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { RunWorkflowForm } from '../components/RunWorkflowForm'
import { TemplateErrors } from '../components/TemplateErrors'
import { TemplateGraphView } from '../components/TemplateGraphView'
import { TemplateInputs } from '../components/TemplateInputs'
import { TemplateWarnings } from '../components/TemplateWarnings'
import { Tabs } from '../components/Tabs'
import { TemplateWorkflowsTab } from '../components/TemplateWorkflowsTab'
import {
  fetchProjectDetail,
  fetchTemplateDetail,
  launchWorkflow,
  projectKeys,
  repositoryQuery,
  startPointsQuery,
  templateKeys,
  templateWorkflowsQuery,
} from '../lib/api'
import { formatProject, projectPath, workflowPath } from '../lib/format'
import { TEMPLATE_TABS, templateTab } from '../lib/templateTab'
import { useTabParam } from '../lib/useTabParam'

export function TemplatePage() {
  const { projectId = '', name = '' } = useParams<{ projectId: string; name: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedStepId = searchParams.get('step')
  const [tab, selectTab] = useTabParam(templateTab, 'steps')
  const navigate = useNavigate()
  const [runFormOpen, setRunFormOpen] = useState(false)

  const template = useQuery({
    queryKey: templateKeys.detail(projectId, name),
    queryFn: () => fetchTemplateDetail(projectId, name),
  })
  // The project's name for the link back; the link works before it loads.
  const project = useQuery({
    queryKey: projectKeys.detail(projectId),
    queryFn: () => fetchProjectDetail(projectId),
  })

  const run = useMutation({
    mutationFn: launchWorkflow,
    onSuccess: (result) => {
      if (result.ok) navigate(workflowPath(result.workflowId))
    },
  })

  const numericProjectId = Number(projectId)

  // What a new Workflow worktree needs, read only while the Run form is open
  // (`none` has no repository): the root's Repository status and the Start
  // points, kept live by `live.ts`.
  const readsWanted = runFormOpen && Number.isInteger(numericProjectId)
  const repository = useQuery(repositoryQuery(numericProjectId, readsWanted))
  const startPoints = useQuery(startPointsQuery(numericProjectId, readsWanted))

  // The template's series, read only while its tab is on screen; `none` has
  // no templates.
  const workflows = useQuery(
    templateWorkflowsQuery(
      numericProjectId,
      name,
      tab === 'workflows' && Number.isInteger(numericProjectId),
    ),
  )

  const selectStep = useCallback(
    (stepId: string | null) => {
      setSearchParams(
        (current) => {
          const next = new URLSearchParams(current)
          if (stepId === null) next.delete('step')
          else next.set('step', stepId)
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams],
  )

  const backTo = `/projects/${encodeURIComponent(projectId)}`

  if (template.isPending) {
    return <p className="p-8 text-neutral-500">Loading template…</p>
  }
  if (template.isError) {
    return <p className="p-8 text-red-600">Could not load this template. Retrying…</p>
  }
  if (!template.data.found) {
    return (
      <main className="mx-auto max-w-3xl p-8">
        <h1 className="text-2xl font-semibold">Template not found</h1>
        <p className="mt-2 text-neutral-500">
          No template {name} in project {projectId}.
        </p>
        <p className="mt-4">
          <Link to={backTo} className="underline">
            Back to the project
          </Link>
        </p>
      </main>
    )
  }

  const { detail } = template.data
  const projectLabel =
    project.data?.found === true ? formatProject(project.data.detail.project.root) : 'Project'
  const projectLink =
    project.data?.found === true ? projectPath(project.data.detail.project.id) : backTo

  // A Workflow runs in the project's root or one of its worktrees: the
  // button waits for the project, and only a valid template can run.
  const runnableProject =
    project.data?.found === true && project.data.detail.project.id !== null
      ? project.data.detail
      : null
  const projectRoot = runnableProject?.project.root ?? null
  let runError: string | null = null
  if (run.data?.ok === false) runError = run.data.message
  else if (run.isError) runError = 'Could not start the workflow. Try again.'

  function closeRunForm() {
    run.reset()
    setRunFormOpen(false)
  }

  return (
    <div className="flex h-full flex-col">
      <header className="shrink-0 border-b border-neutral-200 px-4 py-2">
        <div className="flex flex-wrap items-baseline gap-4">
          <Link to={projectLink} className="text-sm underline">
            {`← ${projectLabel}`}
          </Link>
          <h1 className="text-lg font-semibold">{detail.name}</h1>
          {detail.in_repository && (
            <span className="font-mono text-xs text-neutral-500">
              {`.vibetrace/workflows/${detail.name}.yaml`}
            </span>
          )}
          {detail.in_repository && detail.steps !== null && projectRoot !== null && !runFormOpen && (
            <button
              type="button"
              onClick={() => setRunFormOpen(true)}
              className="ml-auto rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
            >
              Run
            </button>
          )}
        </div>
        {detail.description !== null && (
          <p className="mt-1 text-sm text-neutral-600">{detail.description}</p>
        )}
        {!detail.in_repository && (
          <p role="note" className="mt-1 text-sm text-amber-700">
            This template is no longer in the repository. Its last frozen template, as its newest
            workflow ran it, is shown below.
          </p>
        )}
      </header>

      {runFormOpen && detail.steps !== null && runnableProject !== null && projectRoot !== null && (
        <RunWorkflowForm
          templateName={detail.name}
          root={projectRoot}
          worktrees={runnableProject.worktrees}
          inputs={detail.inputs}
          steps={detail.steps}
          worktreeReads={{
            statuses: repository.data ?? null,
            repositoryError: repository.error
              ? `Could not read the repository: ${repository.error.message}`
              : null,
            startPoints: startPoints.data ?? null,
            startPointsError: startPoints.error
              ? `Could not read the start points: ${startPoints.error.message}`
              : null,
          }}
          error={runError}
          pending={run.isPending}
          onSubmit={(choice) => {
            if (runnableProject.project.id !== null) {
              run.mutate({
                projectId: runnableProject.project.id,
                template: detail.name,
                cwd: choice.cwd,
                newWorktree: choice.newWorktree,
                name: choice.name,
                workflowInputs: choice.workflowInputs,
                inputs: choice.inputs,
              })
            }
          }}
          onCancel={closeRunForm}
        />
      )}

      <Tabs
        tabs={TEMPLATE_TABS}
        value={tab}
        onChange={selectTab}
        className="shrink-0 px-4 text-sm"
      />

      {tab === 'workflows' ? (
        <main className="overflow-y-auto px-6 pb-6">
          <TemplateWorkflowsTab
            rows={workflows.data ?? null}
            error={workflows.isError ? 'Could not read the workflows of this template.' : null}
            onOpen={(workflowId) => navigate(workflowPath(workflowId))}
          />
        </main>
      ) : detail.steps === null ? (
        <main className="overflow-y-auto p-6">
          <TemplateErrors errors={detail.errors} />
        </main>
      ) : (
        <>
          <TemplateWarnings warnings={detail.warnings} />
          <TemplateInputs inputs={detail.inputs} />
          <TemplateGraphView
            graphKey={`${projectId}/${detail.name}`}
            steps={detail.steps}
            selectedStepId={selectedStepId}
            onSelectStep={selectStep}
          />
        </>
      )}
    </div>
  )
}
