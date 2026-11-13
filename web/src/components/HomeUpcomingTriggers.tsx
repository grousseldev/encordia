// The Home's "Upcoming triggers" block (spec #433): the armed
// Triggers of every project that have a Next due time, in the order
// `upcomingTriggers` gives, with no pagination and no action: the Trigger's
// page is where one acts. A row has its name (a link to the Trigger), its
// project (a link to the project), its kind, its template and the Next due
// line, whose `title` is the relative time. The block is always there: during
// the Trigger pause it says since when, otherwise an empty list says there is
// no upcoming Trigger. A project whose Triggers could not be read is counted
// in a discreet line, and the others are listed all the same; a pause that
// could not be read is said too, and then an empty list is not called empty.

import { Link } from 'react-router'
import type { TriggerPause } from '../bindings/TriggerPause'
import { formatTimestamp, plural, projectPath, triggerPath } from '../lib/format'
import { nextDueLine } from '../lib/triggerChecks'
import { TRIGGER_KINDS } from '../lib/triggerState'
import type { UpcomingTrigger } from '../lib/upcomingTriggers'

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
      <h2 className="text-lg font-semibold">Upcoming triggers</h2>
      {paused && (
        <p className="mt-2 text-sm text-amber-700">
          {pause.since === null
            ? 'Triggers paused'
            : `Triggers paused since ${formatTimestamp(pause.since)}`}
        </p>
      )}
      {pauseFailed && (
        <p className="mt-2 text-sm text-red-600">Could not read the Trigger pause.</p>
      )}
      {rows.length === 0 && !paused && !pauseFailed && (
        <p className="mt-2 text-neutral-500">No upcoming trigger.</p>
      )}
      {rows.length > 0 && (
        <ul className="mt-2 divide-y divide-neutral-200 rounded border border-neutral-200">
          {rows.map(({ project, trigger }) => {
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
                <Link to={projectPath(project.id)} className="text-sm underline">
                  {project.name}
                </Link>
                <span className="text-sm text-neutral-500">
                  {trigger.kind === null ? '' : TRIGGER_KINDS[trigger.kind]}
                </span>
                {trigger.template !== null && (
                  <span className="text-sm text-neutral-600">{trigger.template}</span>
                )}
                {next !== null && (
                  <span className="ml-auto text-sm tabular-nums text-neutral-700" title={next.title}>
                    {next.text}
                  </span>
                )}
              </li>
            )
          })}
        </ul>
      )}
      {failedProjects > 0 && (
        <p className="mt-2 text-sm text-red-600">
          {`Could not read the triggers of ${plural(failedProjects, 'project')}.`}
        </p>
      )}
    </section>
  )
}
