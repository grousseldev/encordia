// A project's repository: its branch, with a git branch icon, and where it
// stands against its upstream. Git changes send no SSE event, so it polls.
// Shows nothing until known or when the project is not a git repository.

import { useQuery } from '@tanstack/react-query'
import { fetchRepoStatus, repoKeys } from '../lib/api'
import { shouldRetry } from '../lib/auth'
import { repoSyncLabel } from '../lib/repo'

function BranchIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      width="14"
      height="14"
      fill="currentColor"
      aria-hidden="true"
      className="shrink-0"
    >
      <path d="M9.5 3.25a2.25 2.25 0 1 1 3 2.122V6A2.5 2.5 0 0 1 10 8.5H6a1 1 0 0 0-1 1v1.128a2.251 2.251 0 1 1-1.5 0V5.372a2.25 2.25 0 1 1 1.5 0v1.836A2.5 2.5 0 0 1 6 7h4a1 1 0 0 0 1-1v-.628A2.25 2.25 0 0 1 9.5 3.25Zm-6 0a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0Zm8.25-.75a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5ZM4.25 12a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Z" />
    </svg>
  )
}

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
