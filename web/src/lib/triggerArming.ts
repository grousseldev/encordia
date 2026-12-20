// The arming dialog's rules (milestone 10, spec #387, ticket #393): the place
// the user chose, the body the arm request sends, when Arm is off, and how a
// refusal reads. The dialog and the request belong to the components and
// `api.ts` around them.

import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { WorkflowPlace } from './api'
import {
  NEW_WORKFLOW_WORKTREE,
  type WorkflowWorktreeChoice,
} from './workflowWorktree'

/** The place the dialog's choice stands for: none for a template with a
 * Start ref (`startFrom`), else a new Workflow worktree from
 * the Start point, or the directory itself. A new Workflow worktree that
 * became unavailable (a refetch) is no longer the choice: the root is. */
export function armingPlace(
  chosen: string,
  root: string,
  choice: WorkflowWorktreeChoice,
  startFrom: string | null = null,
): WorkflowPlace {
  if (startFrom !== null) return { startRef: true }
  if (chosen !== NEW_WORKFLOW_WORKTREE) return { cwd: chosen }
  return choice.available ? { newWorktree: { from: choice.from } } : { cwd: root }
}

/** The body of `POST /api/projects/{id}/triggers/{name}/arm`: the hash of the
 * files the user read, exactly one place and, when the dialog asked (a
 * trigger with a Baseline check), whether the current Occurrences are
 * included. */
export function armingBody(
  fingerprint: string,
  place: WorkflowPlace,
  includeCurrent?: boolean,
):
  | { fingerprint: string; cwd: string; include_current?: boolean }
  | { fingerprint: string; new_worktree: { from: string }; include_current?: boolean }
  | { fingerprint: string; include_current?: boolean } {
  const where =
    'cwd' in place
      ? { cwd: place.cwd }
      : 'newWorktree' in place
        ? { new_worktree: place.newWorktree }
        : {}
  return includeCurrent === undefined
    ? { fingerprint, ...where }
    : { fingerprint, ...where, include_current: includeCurrent }
}

/** Arm is off while a request is on its way, and for a file that has errors
 * or is gone. */
export function armDisabled(detail: TriggerDetail, pending: boolean): boolean {
  return (
    pending ||
    detail.errors.length > 0 ||
    detail.state === 'invalid' ||
    detail.state === 'removed'
  )
}

/** What the dialog says of a refused arm request. A `409` is the files
 * changing between the read and the request (the Start point no longer
 * clean is a `409` too: the server's text tells which). */
export function armRefusal(status: number, message: string): string {
  if (status !== 409) return message
  return `The files changed since you opened this dialog, or the start point is no longer clean. The diff above is read again: read it before arming. (${message})`
}

/** The trigger the arming dialog is about, as its detail read. */
export type ArmTarget =
  | { state: 'loading' }
  | { state: 'ready'; detail: TriggerDetail }
  | { state: 'unavailable'; message: string }

/** The dialog's trigger from its detail query: its last answer wins over a
 * failed refetch; a trigger gone since the list was read never leaves the
 * dialog loading. */
export function armTarget(data: TriggerDetail | null | undefined, failed: boolean): ArmTarget {
  if (data === undefined) {
    return failed
      ? { state: 'unavailable', message: 'Could not read the trigger. Close and try again.' }
      : { state: 'loading' }
  }
  if (data === null) {
    return { state: 'unavailable', message: 'This trigger is no longer in the project.' }
  }
  return { state: 'ready', detail: data }
}
