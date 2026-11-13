// The Triggers the Home's "Triggers needing review" block lists (issue #443):
// the `needs_review` ones, taken from the reads "Upcoming triggers" already
// has. Pure: the page runs the requests, the component draws the rows.

import type { ProjectTriggerList, UpcomingTrigger } from './upcomingTriggers'

/** The `needs_review` Triggers, by project name then Trigger name. */
export function triggersNeedingReview(lists: ProjectTriggerList[]): UpcomingTrigger[] {
  const rows: UpcomingTrigger[] = []
  for (const { project, triggers } of lists) {
    for (const trigger of triggers) {
      if (trigger.state === 'needs_review') rows.push({ project, trigger })
    }
  }
  return rows.sort(
    (a, b) =>
      a.project.name.localeCompare(b.project.name) || a.trigger.name.localeCompare(b.trigger.name),
  )
}
