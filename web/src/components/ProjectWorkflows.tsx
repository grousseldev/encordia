// The project page's "Workflows" section (milestone 6, spec #97): one row
// per Workflow of the project, newest first (the API's order), with its name
// (a link to its page), template, status and launch date. The list belongs
// to the page around it (`ProjectPage`); `null` is a list not loaded yet.

import { Link } from 'react-router'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { formatTimestamp, workflowPath } from '../lib/format'
import { StatusBadge } from './StatusBadge'

export function ProjectWorkflows({ workflows }: { workflows: WorkflowRow[] | null }) {
  return (
    <section className="mt-6">
      <h2 className="text-lg font-semibold">Workflows</h2>
      <WorkflowList workflows={workflows} />
    </section>
  )
}

function WorkflowList({ workflows }: { workflows: WorkflowRow[] | null }) {
  if (workflows === null) {
    return <p className="mt-2 text-sm text-neutral-500">Loading workflows…</p>
  }
  if (workflows.length === 0) {
    return (
      <p className="mt-2 text-sm text-neutral-500">
        No workflow yet. Run a template from the Overview tab.
      </p>
    )
  }
  return (
    <ul className="mt-2 grid grid-cols-[minmax(0,1fr)_auto_auto_auto] gap-x-4 text-sm">
      {workflows.map((workflow) => (
        <li
          key={workflow.id}
          className="col-span-full grid grid-cols-subgrid items-baseline border-b border-neutral-100 py-2"
        >
          <Link to={workflowPath(workflow.id)} className="font-medium underline">
            {workflow.name}
          </Link>
          <span className="whitespace-nowrap text-neutral-600">{workflow.template_name}</span>
          <StatusBadge status={workflow.status} />
          <span className="whitespace-nowrap text-neutral-500">
            {formatTimestamp(workflow.started_at)}
          </span>
        </li>
      ))}
    </ul>
  )
}
