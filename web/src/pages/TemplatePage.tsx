// The `/projects/{projectId}/templates/{name}` route (milestone 5, spec
// #87): a template's header (project link, name, description, file path in
// the repository), then its step graph with a side panel for the step
// `?step=<id>` selects, or, for an invalid template, its error list; a
// `404` shows "template not found". Templates are read on demand: no live
// refresh. A valid template has a "Run" button (milestone 6, spec #97): its
// form launches a Workflow and opens its page. The form is open while the
// URL has `?run`, so the project page's "Run" shortcut lands on it open.

import { useMutation, useQuery } from '@tanstack/react-query'
import { useCallback } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { RunWorkflowForm } from '../components/RunWorkflowForm'
import { TemplateErrors } from '../components/TemplateErrors'
import { TemplateGraphView } from '../components/TemplateGraphView'
import {
  fetchProjectDetail,
  fetchTemplateDetail,
  launchWorkflow,
  projectKeys,
  templateKeys,
} from '../lib/api'
import { formatProject, projectPath, workflowPath } from '../lib/format'

export function TemplatePage() {
  const { projectId = '', name = '' } = useParams<{ projectId: string; name: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedStepId = searchParams.get('step')
  const navigate = useNavigate()
  const runFormOpen = searchParams.has('run')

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

  /** Sets (or, with `null`, removes) one query parameter, keeping the others. */
  const setParam = useCallback(
    (key: 'step' | 'run', value: string | null) => {
      setSearchParams(
        (current) => {
          const next = new URLSearchParams(current)
          if (value === null) next.delete(key)
          else next.set(key, value)
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams],
  )
  const selectStep = useCallback((stepId: string | null) => setParam('step', stepId), [setParam])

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
    setParam('run', null)
  }

  return (
    <div className="flex h-full flex-col">
      <header className="shrink-0 border-b border-neutral-200 px-4 py-2">
        <div className="flex flex-wrap items-baseline gap-4">
          <Link to={projectLink} className="text-sm underline">
            {`← ${projectLabel}`}
          </Link>
          <h1 className="text-lg font-semibold">{detail.name}</h1>
          <span className="font-mono text-xs text-neutral-500">
            {`.vibetrace/workflows/${detail.name}.yaml`}
          </span>
          {detail.steps !== null && projectRoot !== null && !runFormOpen && (
            <button
              type="button"
              onClick={() => setParam('run', '')}
              className="ml-auto rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
            >
              Run
            </button>
          )}
        </div>
        {detail.description !== null && (
          <p className="mt-1 text-sm text-neutral-600">{detail.description}</p>
        )}
      </header>

      {runFormOpen && runnableProject !== null && projectRoot !== null && (
        <RunWorkflowForm
          templateName={detail.name}
          root={projectRoot}
          worktrees={runnableProject.worktrees}
          error={runError}
          pending={run.isPending}
          onSubmit={(choice) => {
            if (runnableProject.project.id !== null) {
              run.mutate({
                projectId: runnableProject.project.id,
                template: detail.name,
                cwd: choice.cwd,
                name: choice.name,
              })
            }
          }}
          onCancel={closeRunForm}
        />
      )}

      {detail.steps === null ? (
        <main className="overflow-y-auto p-6">
          <TemplateErrors errors={detail.errors} />
        </main>
      ) : (
        <TemplateGraphView
          graphKey={`${projectId}/${detail.name}`}
          steps={detail.steps}
          selectedStepId={selectedStepId}
          onSelectStep={selectStep}
        />
      )}
    </div>
  )
}
