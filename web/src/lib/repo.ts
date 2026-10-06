import type { RepoStatus } from '../bindings/RepoStatus'

/** The sync state of a branch against its upstream, in words. */
export function repoSyncLabel(status: RepoStatus): string {
  const parts: string[] = []
  if (status.upstream === null) {
    parts.push('no upstream')
  } else if (status.ahead === 0 && status.behind === 0) {
    parts.push('up to date')
  } else {
    if (status.ahead > 0) parts.push(`${status.ahead} ahead`)
    if (status.behind > 0) parts.push(`${status.behind} behind`)
  }
  if (status.dirty) parts.push('uncommitted changes')
  return parts.join(', ')
}
