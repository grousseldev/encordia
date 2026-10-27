// The Directory diff of a session (spec #298, ADR 0030), for the Diff tab of
// the session page's side panel. Loaded only while the tab is on screen:
// git runs on each read, nothing is stored.

import { useQuery } from '@tanstack/react-query'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import { fetchDirectoryDiff, sessionKeys } from './api'

/** `missing` when the server no longer knows the session. A directory with
 * no diff is `ready`, its `reason` set. */
export type LoadedDirectoryDiff =
  | { status: 'loading' }
  | { status: 'error' }
  | { status: 'missing' }
  | { status: 'ready'; diff: DirectoryDiff }

/** The query of one session's diff; `enabled` is false while the tab is not
 * displayed, so nothing is fetched. */
export function directoryDiffQuery(source: string, sessionId: string, enabled: boolean) {
  return {
    queryKey: sessionKeys.diff(source, sessionId),
    queryFn: () => fetchDirectoryDiff(source, sessionId),
    enabled,
  }
}

export function useDirectoryDiff(
  source: string,
  sessionId: string,
  enabled: boolean,
): LoadedDirectoryDiff {
  const query = useQuery(directoryDiffQuery(source, sessionId, enabled))
  if (query.isError) return { status: 'error' }
  if (query.isPending) return { status: 'loading' }
  if (!query.data.found) return { status: 'missing' }
  return { status: 'ready', diff: query.data.diff }
}
