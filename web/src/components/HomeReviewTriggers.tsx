// The Home's "Triggers needing review" block (issue #443): the Triggers whose
// texts changed since they were armed, in the order `triggersNeedingReview`
// gives, with no pagination and no action: the Re-arm is on the project page,
// which the name and the project heading link to; rows are grouped by
// project (the heading shows the group's Trigger count), each group folds and
// starts folded. The block is not there when the list is empty.

import { Link } from 'react-router'
import { projectPath } from '../lib/format'
import { groupByProject } from '../lib/groupByProject'
import { TRIGGER_KINDS, triggerBadge } from '../lib/triggerState'
import type { UpcomingTrigger } from '../lib/upcomingTriggers'
import { ProjectGroup } from './ProjectGroup'

export interface HomeReviewTriggersProps {
  rows: UpcomingTrigger[]
}

export function HomeReviewTriggers({ rows }: HomeReviewTriggersProps) {
  if (rows.length === 0) return null
  return (
    <section className="mt-6">
      <h2 className="font-display text-lg font-semibold">Triggers needing review</h2>
      <div
        className={`mt-2 divide-y divide-warning/30 overflow-hidden rounded-lg border border-warning/30 ${triggerBadge('needs_review').style}`}
      >
        {groupByProject(rows, (row) => row.project).map((group) => (
          <ProjectGroup
            key={group.project.id}
            project={group.project}
            defaultOpen={false}
            count={group.rows.length}
            tone="warning"
          >
            <ul className="divide-y divide-warning/30">
              {group.rows.map(({ project, trigger }) => (
                <li
                  key={`${project.id}/${trigger.name}`}
                  className="flex flex-wrap items-baseline gap-x-3 gap-y-1 px-3 py-2"
                >
                  <Link to={projectPath(project.id)} className="font-medium underline">
                    {trigger.name}
                  </Link>
                  <span className="text-sm">
                    {trigger.kind === null ? '' : TRIGGER_KINDS[trigger.kind]}
                  </span>
                  {trigger.template !== null && <span className="text-sm">{trigger.template}</span>}
                </li>
              ))}
            </ul>
          </ProjectGroup>
        ))}
      </div>
    </section>
  )
}
