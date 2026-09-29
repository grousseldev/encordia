// The `/projects/{projectId}` route (spec #63): a project's summary and
// sessions, with Hide/Unhide. `projectId` is a numeric id or `none` (the
// virtual "No project"); an id the API answers `404` for shows "Project
// not found".

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useParams } from 'react-router'
import { ProjectNotFound, ProjectView } from '../components/ProjectView'
import { fetchProjectDetail, projectKeys, setProjectHidden } from '../lib/api'

export function ProjectPage() {
  const { projectId = '' } = useParams<{ projectId: string }>()
  const queryClient = useQueryClient()

  const { data, isPending, isError } = useQuery({
    queryKey: projectKeys.detail(projectId),
    queryFn: () => fetchProjectDetail(projectId),
  })

  const hide = useMutation({
    mutationFn: ({ id, hidden }: { id: number; hidden: boolean }) => setProjectHidden(id, hidden),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: projectKeys.all() }),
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

  const id = data.detail.project.id
  return (
    <ProjectView
      detail={data.detail}
      onSetHidden={(hidden) => {
        if (id !== null) hide.mutate({ id, hidden })
      }}
      pending={hide.isPending}
      error={hide.isError ? 'Could not update the project. Try again.' : null}
    />
  )
}
