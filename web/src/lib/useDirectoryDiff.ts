// The Directory diff of a session (spec #298, ADR 0030), for the Diff tab of
// the session page's side panel. Loaded only while the tab is on screen: git
// runs on each read, nothing is stored. A read happens when the tab opens,
// when the base changes, on Refresh, on the window's focus and when `live.ts`
// invalidates the key (a read in flight is neither cancelled nor doubled
// there).

import { queryOptions, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import { fetchDirectoryDiff, sessionKeys } from './api'

/** `missing` when the server no longer knows the session. A directory with
 * no diff is `ready`, its `reason` set. `base` is the base asked for: the
 * server answers Uncommitted to a Branch it cannot offer, so the one that is
 * selected is `selectedBase(base, diff.available_bases)`. */
export type LoadedDirectoryDiff =
  | { status: 'loading' }
  | { status: 'error' }
  | { status: 'missing' }
  | {
      status: 'ready'
      diff: DirectoryDiff
      base: DirectoryDiffBase
      onSelectBase: (base: DirectoryDiffBase) => void
      refreshing: boolean
      refresh: () => void
    }

/** Each base's label in the Directory diff's switch, and in a Step
 * terminal's. */
export const BASE_LABELS: Record<DirectoryDiffBase, string> = {
  branch: 'Branch',
  head: 'Uncommitted',
}

/** The base the switch shows as selected: the one asked for when it is
 * offered, else the first offered (`branch` first). */
export function selectedBase(
  asked: DirectoryDiffBase,
  available: DirectoryDiffBase[],
): DirectoryDiffBase | null {
  return available.includes(asked) ? asked : (available[0] ?? null)
}

/** The query of one session's diff against `base`; `enabled` is false while
 * the tab is not displayed, so nothing is fetched. */
export function directoryDiffQuery(
  source: string,
  sessionId: string,
  base: DirectoryDiffBase,
  enabled: boolean,
) {
  return queryOptions({
    queryKey: sessionKeys.diff(source, sessionId, base),
    queryFn: () => fetchDirectoryDiff(source, sessionId, base),
    enabled,
    // The files change under the tab: a window that gets the focus back
    // reads again. TanStack Query joins a read already in flight.
    refetchOnWindowFocus: true,
    // A base just chosen keeps the session's files on screen until its own
    // arrive, so the switch does not vanish meanwhile; another session's
    // files are never shown.
    placeholderData: (previous, previousQuery) =>
      previousQuery?.queryKey[1] === source && previousQuery.queryKey[2] === sessionId
        ? previous
        : undefined,
  })
}

/** `heldBase` is a base the caller holds: the hook then keeps no state of
 * its own and `onSelectBase` does nothing. */
export function useDirectoryDiff(
  source: string,
  sessionId: string,
  enabled: boolean,
  heldBase?: DirectoryDiffBase,
): LoadedDirectoryDiff {
  // Without a held base, the base is the user's choice for this session:
  // another session starts on Branch again.
  const session = `${source}/${sessionId}`
  const [chosen, setChosen] = useState<{
    session: string
    base: DirectoryDiffBase
  }>({
    session,
    base: 'branch',
  })
  const base = heldBase ?? (chosen.session === session ? chosen.base : 'branch')
  const query = useQuery(directoryDiffQuery(source, sessionId, base, enabled))
  if (query.isError) return { status: 'error' }
  if (query.isPending) return { status: 'loading' }
  if (!query.data.found) return { status: 'missing' }
  return {
    status: 'ready',
    diff: query.data.diff,
    base,
    onSelectBase: (next) => {
      if (heldBase === undefined) setChosen({ session, base: next })
    },
    refreshing: query.isFetching,
    refresh: () => {
      void query.refetch({ cancelRefetch: false })
    },
  }
}
