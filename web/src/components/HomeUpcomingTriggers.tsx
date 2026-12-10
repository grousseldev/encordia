// The Home's "Upcoming triggers" block (spec #433): the armed
// Triggers of every project that have a Next due time, in the order
// `upcomingTriggers` gives, with no pagination and no action: the Trigger's
// page is where one acts. Rows are grouped by project under a heading (a link
// to the project, with the group's Trigger count); a group folds, and starts
// folded. A row has its name (a
// link to the Trigger), its kind, its template and the Next due line, whose
// `title` is the relative time. The block is always there: during the Trigger
// pause it says since when, otherwise an empty list says there is no upcoming
// Trigger. A project whose Triggers could not be read is counted in a discreet
// line, and the others are listed all the same; a pause that could not be read
// is said too, and then an empty list is not called empty.

import { Link } from 'react-router'
import type { TriggerPause } from '../bindings/TriggerPause'
import { formatTimestamp, plural, triggerPath } from '../lib/format'
import { groupByProject } from '../lib/groupByProject'
import { nextDueLine } from '../lib/triggerChecks'
import { TRIGGER_KINDS } from '../lib/triggerState'
import type { UpcomingTrigger } from '../lib/upcomingTriggers'
import { EmptyState } from './EmptyState'
import { ProjectGroup } from './ProjectGroup'

export interface HomeUpcomingTriggersProps {
  rows: UpcomingTrigger[]
  /** The Trigger pause as read, `null` until it is. */
  pause: TriggerPause | null
  /** The Trigger pause could not be read: whether the Triggers are paused is
   * unknown, so an empty list is not called empty. */
  pauseFailed: boolean
  /** How many projects' Triggers could not be read. */
  failedProjects: number
  /** The instant the times are written against. */
  now: Date
}

export function HomeUpcomingTriggers({
  rows,
  pause,
  pauseFailed,
  failedProjects,
  now,
}: HomeUpcomingTriggersProps) {
  const paused = pause?.paused === true
  return (
    <section className="mt-6">
      <h2 className="font-display text-lg font-semibold">Upcoming triggers</h2>
      {paused && (
        <p className="mt-2 text-sm text-warning">
          {pause.since === null
            ? 'Triggers paused'
            : `Triggers paused since ${formatTimestamp(pause.since)}`}
        </p>
      )}
      {pauseFailed && <p className="mt-2 text-sm text-error">Could not read the Trigger pause.</p>}
      {rows.length === 0 && !paused && !pauseFailed && (
        <EmptyState className="mt-2">No upcoming trigger.</EmptyState>
      )}
      {rows.length > 0 && (
        <div className="mt-2 divide-y divide-border overflow-hidden card">
          {groupByProject(rows, (row) => row.project).map((group) => (
            <ProjectGroup
              key={group.project.id}
              project={group.project}
              defaultOpen={false}
              count={group.rows.length}
            >
              <ul className="divide-y divide-border">
                {group.rows.map(({ project, trigger }) => {
                  const next = nextDueLine(trigger, now)
                  return (
                    <li
                      key={`${project.id}/${trigger.name}`}
                      className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-3 py-2"
                    >
                      <Link
                        to={triggerPath(project.id, trigger.name)}
                        className="font-medium underline"
                      >
                        {trigger.name}
                      </Link>
                      <span className="text-sm text-muted">
                        {trigger.kind === null ? '' : TRIGGER_KINDS[trigger.kind]}
                      </span>
                      {trigger.template !== null && (
                        <span className="text-sm text-muted">{trigger.template}</span>
                      )}
                      {next !== null && (
                        <span className="ml-auto text-sm tabular-nums text-text" title={next.title}>
                          {next.text}
                        </span>
                      )}
                    </li>
                  )
                })}
              </ul>
            </ProjectGroup>
          ))}
        </div>
      )}
      {failedProjects > 0 && (
        <p className="mt-2 text-sm text-error">
          {`Could not read the triggers of ${plural(failedProjects, 'project')}.`}
        </p>
      )}
    </section>
  )
}
