// The Workflow page's header (milestone 6, spec #97): project link, name,
// template (a link to its page), directory, status (with the stop reason
// when stopped) and dates.

import { Link } from 'react-router'
import type { StopReason } from '../bindings/StopReason'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import { formatTimestamp, projectPath, templatePath } from '../lib/format'
import { StatusBadge } from './StatusBadge'

const STOP_REASONS: Record<StopReason, string> = {
  user: 'stop requested by you',
  serve: 'serve was stopped',
}

export interface WorkflowHeaderProps {
  workflow: WorkflowDetail
  /** The project's name for the link back (the page knows it once the
   * project is loaded). */
  projectLabel: string
}

export function WorkflowHeader({ workflow, projectLabel }: WorkflowHeaderProps) {
  return (
    <header className="shrink-0 border-b border-neutral-200 px-4 py-2">
      <div className="flex flex-wrap items-baseline gap-4">
        <Link to={projectPath(workflow.project_id)} className="text-sm underline">
          {`← ${projectLabel}`}
        </Link>
        <h1 className="text-lg font-semibold">{workflow.name}</h1>
        <StatusBadge status={workflow.status} />
        {workflow.stop_reason !== null && (
          <span className="text-sm text-neutral-600">{STOP_REASONS[workflow.stop_reason]}</span>
        )}
      </div>
      <p className="mt-1 flex flex-wrap gap-x-6 text-sm text-neutral-600">
        <span>
          {'Template '}
          <Link
            to={templatePath(workflow.project_id, workflow.template_name)}
            className="underline"
          >
            {workflow.template_name}
          </Link>
        </span>
        <span>
          {'Directory '}
          <span className="font-mono text-xs">{workflow.cwd}</span>
        </span>
        <span>{`Started ${formatTimestamp(workflow.started_at)}`}</span>
        {workflow.ended_at !== null && <span>{`Ended ${formatTimestamp(workflow.ended_at)}`}</span>}
      </p>
    </header>
  )
}
