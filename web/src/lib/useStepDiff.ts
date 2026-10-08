// The Step diff of a step or item (spec #177), for the Diff tab of the
// Workflow page's step panel. Modelled on `useMainTimeline`: loaded only
// while the tab is open. `live.ts` refreshes it on the open Workflow's
// `workflow-change`, on a `session-change` naming the session on screen (the
// unit's current one) and on a resync or reconnection; the Refresh button
// refetches it (an edit made in an IDE sends no event).

import { useQuery } from '@tanstack/react-query'
import type { StepDiff } from '../bindings/StepDiff'
import { fetchStepDiff, workflowKeys } from './api'

/** `missing` when no unit is asked for (`unit` `null`), or the server no
 * longer knows the Workflow, step or item. `refresh` refetches. */
export type LoadedStepDiff =
  | { status: 'loading' }
  | { status: 'error' }
  | { status: 'missing' }
  | { status: 'ready'; diff: StepDiff; refreshing: boolean; refresh: () => void }

export interface DiffUnit {
  workflowId: number
  stepId: string
  /** `null` for a step that does not repeat. */
  itemId: string | null
}

/** The query of one unit's diff; `enabled` is false while the tab is
 * closed, so nothing is fetched. */
export function stepDiffQuery(
  workflowId: number,
  stepId: string,
  itemId: string | null,
  enabled: boolean,
) {
  return {
    queryKey: workflowKeys.diff(workflowId, stepId, itemId),
    queryFn: () => fetchStepDiff(workflowId, stepId, itemId),
    enabled,
  }
}

/** `unit` is `null` when the caller does not want the diff loaded: the tab
 * is closed, or the shown step has no diff of its own (a repeated step
 * shown without an item). */
export function useStepDiff(unit: DiffUnit | null): LoadedStepDiff {
  const query = useQuery(
    stepDiffQuery(unit?.workflowId ?? 0, unit?.stepId ?? '', unit?.itemId ?? null, unit !== null),
  )
  if (unit === null) return { status: 'missing' }
  if (query.isError) return { status: 'error' }
  if (query.isPending) return { status: 'loading' }
  if (!query.data.found) return { status: 'missing' }
  return {
    status: 'ready',
    diff: query.data.diff,
    refreshing: query.isFetching,
    refresh: () => {
      void query.refetch()
    },
  }
}
