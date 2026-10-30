// The Run box's new Workflow worktree choice (milestone 6j, ADR 0032, spec
// #328, ticket #334): when it is offered, which Start point it starts from
// and why it is not. The root's reason to refuse comes from the Repository
// status the page reads; the Start points (each with its cleanliness, read
// from git as of the last fetch) from their own route.

import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { StartPoint } from '../bindings/StartPoint'

/** The value of the working-directory choice that stands for a new Workflow
 * worktree: never an absolute path, so it cannot be a `cwd`. */
export const NEW_WORKFLOW_WORKTREE = 'new-workflow-worktree'

/** What the page has read: the Repository status of the project's
 * directories (root first) and the Start points, each `null` until read,
 * with the error of the last read that failed. */
export interface WorkflowWorktreeReads {
  statuses: RepositoryStatus[] | null
  repositoryError: string | null
  startPoints: StartPoint[] | null
  startPointsError: string | null
}

export type WorkflowWorktreeChoice =
  | { available: true; startPoints: StartPoint[]; from: string }
  | { available: false; reason: string }

/** Whether a new Workflow worktree can be made, and from which Start point:
 * the one `chosen` while it is still clean, else the first clean one (the
 * Default branch, which the list gives first and always counts clean). */
export function workflowWorktreeChoice(
  reads: WorkflowWorktreeReads,
  chosen: string | null,
): WorkflowWorktreeChoice {
  const { statuses, repositoryError, startPoints, startPointsError } = reads
  if (repositoryError !== null) return { available: false, reason: repositoryError }
  const root = statuses?.[0]
  if (root === undefined) return { available: false, reason: 'Reading the repository…' }
  if (root.state === 'unavailable') {
    return { available: false, reason: root.reason ?? 'The repository is unavailable.' }
  }
  if (startPointsError !== null) return { available: false, reason: startPointsError }
  if (startPoints === null) return { available: false, reason: 'Reading the start points…' }
  const clean = startPoints.filter((point) => point.clean)
  const kept = clean.find((point) => point.ref === chosen)
  const from = kept ?? clean[0]
  if (from === undefined) return { available: false, reason: 'no start point is clean' }
  return { available: true, startPoints, from: from.ref }
}
