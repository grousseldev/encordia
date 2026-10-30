// The "New session" form's new Session worktree choice (ADR 0029, spec
// #200, ticket #304): when it is offered and what the form sends. The Default
// branch and the reason to refuse come from the Repository status of the
// project's root, which the page already reads; no new route.

import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { LaunchBody } from './api'
import type { TerminalSource } from './terminal'

/** The value of the working-directory choice that stands for a new Session
 * worktree: never an absolute path, so it cannot be a `cwd`. */
export const NEW_SESSION_WORKTREE = 'new-session-worktree'

export type SessionWorktreeChoice =
  { available: true; ref: string } | { available: false; reason: string }

/** The project's root (the first status) when a new worktree can start
 * from it, else why not: the read's error, the read not done yet, or the
 * root's own reason when it is unavailable (no repository, `git` missing, a
 * bare repository, ...). Shared by the Session and Workflow worktree choices. */
export function availableRoot(
  statuses: RepositoryStatus[] | null,
  error: string | null,
): { available: true; root: RepositoryStatus } | { available: false; reason: string } {
  if (error !== null) return { available: false, reason: error }
  const root = statuses?.[0]
  if (root === undefined) return { available: false, reason: 'Reading the repository…' }
  if (root.state === 'unavailable') {
    return { available: false, reason: root.reason ?? 'The repository is unavailable.' }
  }
  return { available: true, root }
}

/** Whether a new Session worktree can be made, and from which ref: the root's
 * Default branch (the first status), as of the repository's last fetch. */
export function sessionWorktreeChoice(
  statuses: RepositoryStatus[] | null,
  error: string | null,
): SessionWorktreeChoice {
  const found = availableRoot(statuses, error)
  if (!found.available) return found
  const { root } = found
  if (root.default_branch === null) {
    return {
      available: false,
      reason: 'The repository has no Default branch (origin/HEAD, origin/main or origin/master).',
    }
  }
  return { available: true, ref: root.default_branch.ref }
}

export interface NewSessionChoices {
  source: TerminalSource
  model: string
  /** The Session name. */
  name: string
  /** A `cwd`, or `NEW_SESSION_WORKTREE`. */
  place: string
  /** The new Session worktree's name; used for that choice only. */
  worktreeName: string
}

/** The launch body (minus the project) for what the user chose: blank
 * optional fields are left out. */
export function newSessionRequest(choices: NewSessionChoices): LaunchBody {
  const { source, model, name, place, worktreeName } = choices
  const request: LaunchBody =
    place === NEW_SESSION_WORKTREE
      ? { source, new_worktree: worktreeName.trim() === '' ? {} : { name: worktreeName.trim() } }
      : { source, cwd: place }
  if (model.trim() !== '') request.model = model.trim()
  if (name.trim() !== '') request.name = name.trim()
  return request
}
