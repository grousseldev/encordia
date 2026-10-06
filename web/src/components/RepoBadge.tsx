// A project's repository: its branch, with a git branch icon, and where it
// stands against its upstream. Git changes send no SSE event, so it polls.
// Shows nothing until known or when the project is not a git repository.

import { useQuery } from '@tanstack/react-query'
import { fetchRepoStatus, repoKeys } from '../lib/api'
import { shouldRetry } from '../lib/auth'
import { repoSyncLabel } from '../lib/repo'
import { BranchIcon } from './icons'

export function RepoBadge({ projectId }: { projectId: number }) {
  const { data } = useQuery({
    queryKey: repoKeys.status(projectId),
    queryFn: () => fetchRepoStatus(projectId),
    refetchInterval: 10_000,
    retry: shouldRetry,
  })
  if (!data) return null
  return (
    <p
      className="mt-1 flex items-center gap-1.5 text-sm text-neutral-600"
      title={data.upstream ?? undefined}
    >
      <BranchIcon />
      <span className="font-mono">{data.branch ?? '(detached HEAD)'}</span>
      <span>· {repoSyncLabel(data)}</span>
    </p>
  )
}
