// The `/workflows/{workflowId}` route (milestone 6, spec #97): a Workflow's
// header, then the frozen template's step graph with each step's status and
// a side panel for the step `?step=<id>` selects. An unknown or malformed id
// shows "workflow not found". Live: `workflow-change` refetches it (`live.ts`).

import { useQuery } from '@tanstack/react-query'
import { useCallback } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { WorkflowGraphView } from '../components/WorkflowGraphView'
import { WorkflowHeader } from '../components/WorkflowHeader'
import { fetchProjectDetail, fetchWorkflow, projectKeys, workflowKeys } from '../lib/api'
import { formatProject } from '../lib/format'

export function WorkflowPage() {
  const { workflowId = '' } = useParams<{ workflowId: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const selectedStepId = searchParams.get('step')
  const id = /^\d+$/.test(workflowId) ? Number(workflowId) : null

  const workflow = useQuery({
    queryKey: workflowKeys.detail(id ?? 0),
    queryFn: () => fetchWorkflow(id ?? 0),
    enabled: id !== null,
  })
  // The project's name for the link back; the link works before it loads.
  const projectId = workflow.data?.found ? String(workflow.data.workflow.project_id) : null
  const project = useQuery({
    queryKey: projectKeys.detail(projectId ?? ''),
    queryFn: () => fetchProjectDetail(projectId ?? ''),
    enabled: projectId !== null,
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

  if (id === null) {
    return <WorkflowNotFound workflowId={workflowId} />
  }
  if (workflow.isPending) {
    return <p className="p-8 text-neutral-500">Loading workflow…</p>
  }
  if (workflow.isError) {
    return <p className="p-8 text-red-600">Could not load this workflow. Retrying…</p>
  }
  if (!workflow.data.found) {
    return <WorkflowNotFound workflowId={workflowId} />
  }

  const detail = workflow.data.workflow
  const projectLabel =
    project.data?.found === true ? formatProject(project.data.detail.project.root) : 'Project'

  return (
    <div className="flex h-full flex-col">
      <WorkflowHeader workflow={detail} projectLabel={projectLabel} />
      <WorkflowGraphView
        graphKey={`workflow/${detail.id}`}
        steps={detail.steps}
        selectedStepId={selectedStepId}
        onSelectStep={selectStep}
      />
    </div>
  )
}

function WorkflowNotFound({ workflowId }: { workflowId: string }) {
  return (
    <main className="mx-auto max-w-3xl p-8">
      <h1 className="text-2xl font-semibold">Workflow not found</h1>
      <p className="mt-2 text-neutral-500">No workflow {workflowId}.</p>
      <p className="mt-4">
        <Link to="/" className="underline">
          Back to the projects
        </Link>
      </p>
    </main>
  )
}
