// The `/projects/{projectId}/triggers/{name}` route (milestone 10, spec #387,
// ticket #398): one trigger's page (`TriggerView`). It is read on demand and
// kept live by `live.ts`: `trigger-change` and `workflow-change` refetch it
// (a Workflow's end changes its trigger's deferred state), and so do
// `resync` and a reconnect. An unknown trigger, a malformed id or "No
// project" (which has no triggers) shows "trigger not found".

import { useQuery } from '@tanstack/react-query'
import { Link, useParams } from 'react-router'
import { TriggerView } from '../components/TriggerView'
import { fetchProjectDetail, fetchTriggerDetail, projectKeys, triggerKeys } from '../lib/api'
import { formatProject, projectPath } from '../lib/format'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function TriggerPage() {
  const { projectId = '', name = '' } = useParams<{ projectId: string; name: string }>()
  const id = /^\d+$/.test(projectId) ? Number(projectId) : null

  const trigger = useQuery({
    queryKey: triggerKeys.detail(id ?? 0, name),
    queryFn: () => fetchTriggerDetail(id ?? 0, name),
    enabled: id !== null,
  })
  // The project's name for the link back; the link works before it loads.
  const project = useQuery({
    queryKey: projectKeys.detail(projectId),
    queryFn: () => fetchProjectDetail(projectId),
  })

  const triggerFound = id !== null && trigger.data !== null && trigger.data !== undefined
  useDocumentTitle([
    triggerFound ? name : null,
    triggerFound && project.data?.found ? formatProject(project.data.detail.project.root) : null,
  ])

  const backTo = projectPath(id)
  if (id !== null && trigger.isPending) {
    return <p className="p-8 text-muted">Loading trigger…</p>
  }
  if (id !== null && trigger.isError) {
    return <p className="p-8 text-error">Could not load this trigger. Retrying…</p>
  }
  if (id === null || trigger.data === null || trigger.data === undefined) {
    return (
      <main className="mx-auto max-w-7xl p-8">
        <h1 className="text-2xl font-semibold">Trigger not found</h1>
        <p className="mt-2 text-muted">
          No trigger {name} in project {projectId}.
        </p>
        <p className="mt-4">
          <Link to={backTo} className="underline">
            Back to the project
          </Link>
        </p>
      </main>
    )
  }
  const projectLabel =
    project.data?.found === true ? formatProject(project.data.detail.project.root) : 'Project'
  return <TriggerView detail={trigger.data} projectId={id} projectLabel={projectLabel} />
}
