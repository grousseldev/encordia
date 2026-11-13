// The rules of the Home's "Upcoming triggers" block (spec #433):
// which projects it reads, which Triggers it lists and in which order, when
// it waits and which reads it counts as failed. Pure:
// the page runs the requests, the component draws the rows.

import type { ProjectRow } from '../bindings/ProjectRow'
import type { TriggerRow } from '../bindings/TriggerRow'
import { formatProject } from './format'

/** A project whose Triggers the Home reads. */
export interface TriggerProject {
  id: number
  name: string
}

/** The Triggers read for one project. */
export interface ProjectTriggerList {
  project: TriggerProject
  triggers: TriggerRow[]
}

/** One row of the block. */
export interface UpcomingTrigger {
  project: TriggerProject
  trigger: TriggerRow
}

/** The projects to read: the hidden ones and the virtual "No project" (which
 * has no Triggers) are left out. */
export function triggerProjects(projects: ProjectRow[]): TriggerProject[] {
  const shown: TriggerProject[] = []
  for (const project of projects) {
    if (project.hidden || project.id === null) continue
    shown.push({ id: project.id, name: formatProject(project.root) })
  }
  return shown
}

/** Where one read of the block (a project's Triggers or the Trigger pause)
 * stands, as its query tells it. */
export interface TriggerRead {
  data: unknown
  failureCount: number
  errorUpdateCount: number
}

/** A read that has nothing to show and has failed at least once, now
 * (while it retries) or before (a later attempt resets `failureCount`). */
export function readFailed(read: TriggerRead): boolean {
  return read.data === undefined && (read.failureCount > 0 || read.errorUpdateCount > 0)
}

/** True while some project is still on its first attempt: the block waits
 * for those only, not for the retries of a failing one. */
export function awaitingFirstReads(reads: TriggerRead[]): boolean {
  return reads.some((read) => read.data === undefined && !readFailed(read))
}

/** How many projects have no Triggers to show because their read failed. A
 * project whose earlier Triggers are still there is not counted. */
export function failedReads(reads: TriggerRead[]): number {
  return reads.filter(readFailed).length
}

function rank(trigger: TriggerRow): number {
  if (trigger.next_due === 'at_once') return 0
  if (trigger.next_due === 'after_current_check') return 1
  return 2
}

function dueTime(trigger: TriggerRow): number {
  const due = trigger.next_due
  return due === null || typeof due === 'string' ? 0 : new Date(due.at).getTime()
}

/** The armed Triggers that have a Next due time: at once first, then after
 * the current check, then by ascending time. Two Triggers due together keep
 * the order they were given in. */
export function upcomingTriggers(lists: ProjectTriggerList[]): UpcomingTrigger[] {
  const rows: UpcomingTrigger[] = []
  for (const { project, triggers } of lists) {
    for (const trigger of triggers) {
      if (trigger.state === 'armed' && trigger.next_due !== null) rows.push({ project, trigger })
    }
  }
  return rows.sort(
    (a, b) => rank(a.trigger) - rank(b.trigger) || dueTime(a.trigger) - dueTime(b.trigger),
  )
}
