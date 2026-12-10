// The Home's "Workflows in progress (N)" block (milestone 4a, spec #344):
// every `running`, `waiting` or `stopped` Workflow of the projects that are
// not hidden, in the order the server gives, with no pagination and no
// action: the Workflow's page is where one acts. Rows are grouped by project
// under a subtitle: the project's link and its Workflow count. A row has its
// status, its name (a link to the Workflow) and its template, a second line
// saying what is happening, and on the right its Elapsed time and Step cost,
// the figures of the Workflow page's header.

import { Link } from 'react-router'
import type { InProgressWorkflowRow } from '../bindings/InProgressWorkflowRow'
import { formatDurationMs, workflowPath } from '../lib/format'
import { groupByProject } from '../lib/groupByProject'
import { workflowActivity } from '../lib/homeWorkflows'
import { CostText } from './CostText'
import { EmptyState } from './EmptyState'
import { ProjectGroupHeading } from './ProjectGroupHeading'
import { StatusBadge } from './StatusBadge'

export function HomeWorkflows({ workflows }: { workflows: InProgressWorkflowRow[] }) {
  return (
    <section>
      <h2 className="font-display text-lg font-semibold">{`Workflows in progress (${workflows.length})`}</h2>
      {workflows.length === 0 ? (
        <EmptyState className="mt-2">No workflow in progress</EmptyState>
      ) : (
        <div className="mt-2 divide-y divide-border overflow-hidden card">
          {groupByProject(workflows, (workflow) => workflow.project).map((group) => (
            <div key={group.project.id}>
              <ProjectGroupHeading project={group.project} count={group.rows.length} />
              <ul className="divide-y divide-border">
                {group.rows.map((workflow) => (
                  <li
                    key={workflow.id}
                    className="flex items-start justify-between gap-4 px-3 py-2"
                  >
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-baseline gap-2">
                        <StatusBadge status={workflow.status} />
                        <Link to={workflowPath(workflow.id)} className="font-medium underline">
                          {workflow.name}
                        </Link>
                        <span className="text-sm text-muted">{workflow.template_name}</span>
                      </div>
                      <p className="mt-0.5 text-sm text-muted">{workflowActivity(workflow)}</p>
                    </div>
                    <div className="shrink-0 text-right text-sm tabular-nums text-text">
                      <div>{formatDurationMs(workflow.elapsed_ms)}</div>
                      <div>
                        <CostText cost={workflow.cost} />
                      </div>
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      )}
    </section>
  )
}
