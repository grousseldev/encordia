// The Home's "Top projects by cost" block (milestone 4a, ADR 0034): the
// projects that cost the most in the Period, in the order the server gives,
// each with its cost, its Share of the Period's whole cost (hidden projects
// included, ADR 0035, so the Shares may not sum to 100 %), its sessions and
// its last activity. A project links to its Stats tab; "No project", which
// has no tab, to its page. The browser does no sum.

import { Link } from 'react-router'
import type { ProjectActivity } from '../bindings/ProjectActivity'
import { formatTimestamp, plural, projectPath } from '../lib/format'
import { CostText } from './CostText'

/** A Share, a fraction of the Period's cost, as a rounded percentage; empty
 * when the server had no whole to give it against. */
function formatShare(share: number | null): string {
  return share === null ? '' : `${Math.round(share * 100)} %`
}

export function HomeTopProjects({ projects }: { projects: ProjectActivity[] }) {
  return (
    <section className="mt-8">
      <h2 className="text-lg font-semibold">Top projects by cost</h2>
      {projects.length === 0 ? (
        <p className="mt-2 text-neutral-500">No project has cost anything in this period</p>
      ) : (
        <ul className="mt-2 divide-y divide-neutral-200 rounded border border-neutral-200">
          {projects.map((row) => (
            <li
              key={row.project?.id ?? 'none'}
              className="flex flex-wrap items-baseline justify-between gap-4 px-3 py-2"
            >
              <div className="min-w-0">
                <Link
                  to={
                    row.project === null
                      ? projectPath(null)
                      : `${projectPath(row.project.id)}?tab=stats`
                  }
                  className="font-medium underline"
                >
                  {row.project?.name ?? 'No project'}
                </Link>
                <p className="text-sm text-neutral-500">
                  {plural(row.sessions, 'session')} · last activity{' '}
                  {formatTimestamp(row.last_activity)}
                </p>
              </div>
              <div className="shrink-0 text-right text-sm tabular-nums text-neutral-700">
                <div>
                  <CostText cost={row.cost} />
                </div>
                <div>{formatShare(row.share)}</div>
              </div>
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}
