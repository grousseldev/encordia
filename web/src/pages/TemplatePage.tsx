// The `/projects/{projectId}/templates/{name}` route (milestone 5, spec
// #87): a template's header (project link, name, description, file path in
// the repository), then its step graph with a side panel for the step
// `?step=<id>` selects, or, for an invalid template, its error list; a
// `404` shows "template not found". Templates are read on demand: no live
// refresh.

import { useQuery } from '@tanstack/react-query'
import { useCallback } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { TemplateErrors } from '../components/TemplateErrors'
import { TemplateGraphView } from '../components/TemplateGraphView'
import { fetchProjectDetail, fetchTemplateDetail, projectKeys, templateKeys } from '../lib/api'
import { formatProject, projectPath } from '../lib/format'

export function TemplatePage() {
  const { projectId = '', name = '' } = useParams<{ projectId: string; name: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedStepId = searchParams.get('step')

  const template = useQuery({
    queryKey: templateKeys.detail(projectId, name),
    queryFn: () => fetchTemplateDetail(projectId, name),
  })
  // The project's name for the link back; the link works before it loads.
  const project = useQuery({
    queryKey: projectKeys.detail(projectId),
    queryFn: () => fetchProjectDetail(projectId),
  })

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
        </div>
        {detail.description !== null && (
          <p className="mt-1 text-sm text-neutral-600">{detail.description}</p>
        )}
      </header>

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
