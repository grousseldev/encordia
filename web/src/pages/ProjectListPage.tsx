// The `/projects` route (spec #63, moved from `/` by spec #344): the project list, its "Show hidden" filter
// (kept in the URL as `?hidden=1`, so it survives a reload) and the "Add
// project" form.

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useNavigate, useSearchParams } from 'react-router'
import { AddProjectForm } from '../components/AddProjectForm'
import { ProjectList } from '../components/ProjectList'
import { declareProject, fetchProjects, projectKeys } from '../lib/api'
import { projectPath } from '../lib/format'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function ProjectListPage() {
  useDocumentTitle(['Projects'])
  const navigate = useNavigate()
  const queryClient = useQueryClient()
  const [searchParams, setSearchParams] = useSearchParams()
  const showHidden = searchParams.get('hidden') === '1'

  const { data, isPending, isError } = useQuery({
    queryKey: projectKeys.list(),
    queryFn: fetchProjects,
  })

  const declare = useMutation({
    mutationFn: declareProject,
    onSuccess: (result) => {
      if (!result.ok) return
      queryClient.invalidateQueries({ queryKey: projectKeys.all() })
      navigate(projectPath(result.project.id))
    },
  })
  const declareError = declare.data?.ok === false
    ? declare.data.message
    : declare.isError
      ? 'Could not add the project. Try again.'
      : null

  function setShowHidden(checked: boolean) {
    setSearchParams(
      (previous) => {
        const next = new URLSearchParams(previous)
        if (checked) {
          next.set('hidden', '1')
        } else {
          next.delete('hidden')
        }
        return next
      },
      { replace: true },
    )
  }

  return (
    <main className="mx-auto max-w-5xl p-8">
      <h1 className="font-display text-2xl font-semibold">Projects</h1>
      <p className="mt-2 text-muted">
        The git repositories your sessions ran in, most recently active first.
      </p>

      <label className="mt-4 flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={showHidden}
          onChange={(event) => setShowHidden(event.target.checked)}
        />
        Show hidden
      </label>

      <AddProjectForm
        error={declareError}
        pending={declare.isPending}
        onSubmit={(path) => declare.mutate(path)}
      />

      {isPending && <p className="mt-6 text-muted">Loading projects…</p>}

      {isError && <p className="mt-6 text-error">Could not load the project list. Retrying…</p>}

      {data && <ProjectList projects={data} showHidden={showHidden} />}
    </main>
  )
}
