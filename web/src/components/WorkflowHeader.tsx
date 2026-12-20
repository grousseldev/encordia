// The Workflow page's header (milestone 6, spec #97): project link, name,
// template (a link to its page), directory (with its Directory command in a
// `CopyCommand`, milestone 6m, spec #371), status (with the stop reason
// when stopped), dates, a Stop button while the Workflow is running
// or waiting, and a Resume button in its place once it is stopped (spec
// #123), a "Cancel workflow" button next to them (and alone once it failed)
// that asks first (milestone 6g, spec #238), "cancelled <date>" in their
// place once it is cancelled, with the units that had failed, then the
// Workflow's figures (milestone 7c, spec #214). A Workflow a trigger launched
// says so under the title, with the Occurrence key and Subject (milestone 10,
// spec #387).

import { type ReactNode, useState } from 'react'
import { Link } from 'react-router'
import type { StopReason } from '../bindings/StopReason'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import type { WorkflowStats } from '../bindings/WorkflowStats'
import { cdCommand } from '../lib/cdCommand'
import {
  formatDurationMs,
  formatTimestamp,
  projectPath,
  templatePath,
  triggerPath,
  workflowPath,
} from '../lib/format'
import { NOT_RECORDED, WAITING_CAUSES, waitingMs } from '../lib/waiting'
import { CostText } from './CostText'
import { ConfirmDialog } from './ConfirmDialog'
import { CopyCommand } from './CopyCommand'
import { OpenInVsCode } from './OpenInVsCode'
import { StatusBadge } from './StatusBadge'

const STOP_REASONS: Record<StopReason, string> = {
  user: 'stop requested by you',
  serve: 'serve was stopped',
}

export interface WorkflowHeaderProps {
  workflow: WorkflowDetail
  /** The Workflow a Workflow-end trigger fired for, when it is known: the
   * Subject of the line "Launched by trigger" links to it. */
  endedWorkflowId?: number | null
  /** The project's name for the link back (the page knows it once the
   * project is loaded). */
  projectLabel: string
  /** The Stop request: on its way, the server's message for a stop it
   * refused (the Workflow is over already), and the click. */
  stop: { pending: boolean; error: string | null; onStop: () => void }
  /** The same for Resume, which replaces Stop on a stopped Workflow. */
  resume: { pending: boolean; error: string | null; onResume: () => void }
  /** The Cancel request, asked for in a confirmation: on its way, the
   * server's refusal, the click (it resolves to whether the Workflow was
   * cancelled, which closes the confirmation) and the reset of the previous
   * refusal when the confirmation opens. */
  cancel: {
    pending: boolean
    error: string | null
    onCancel: () => Promise<boolean>
    onReset: () => void
  }
}

export function WorkflowHeader({
  workflow,
  endedWorkflowId = null,
  projectLabel,
  stop,
  resume,
  cancel,
}: WorkflowHeaderProps) {
  const [confirming, setConfirming] = useState(false)
  const stoppable = workflow.status === 'running' || workflow.status === 'waiting'
  const stopped = workflow.status === 'stopped'
  const cancellable = stoppable || stopped || workflow.status === 'failed'
  const failedBefore = workflow.status === 'cancelled' ? failedUnits(workflow) : []
  let error: string | null = null
  // A refusal of the other button's request is stale once the status moved.
  if (stopped) error = resume.error
  else if (workflow.status !== 'cancelled') error = stop.error
  return (
    <header className="shrink-0 border-b border-border bg-surface px-4 py-2">
      <div className="flex flex-wrap items-baseline gap-4">
        <Link to={projectPath(workflow.project_id)} className="text-sm underline">
          {`← ${projectLabel}`}
        </Link>
        <h1 className="font-display text-lg font-semibold">{workflow.name}</h1>
        <StatusBadge status={workflow.status} />
        {workflow.stop_reason !== null && (
          <span className="text-sm text-muted">{STOP_REASONS[workflow.stop_reason]}</span>
        )}
        {stoppable && (
          <button
            type="button"
            onClick={stop.onStop}
            disabled={stop.pending}
            className="btn-secondary px-3 py-1 text-sm disabled:opacity-50"
          >
            Stop
          </button>
        )}
        {stopped && (
          <button
            type="button"
            onClick={resume.onResume}
            disabled={resume.pending}
            className="btn-secondary px-3 py-1 text-sm disabled:opacity-50"
          >
            Resume
          </button>
        )}
        {cancellable && (
          <button
            type="button"
            onClick={() => {
              cancel.onReset()
              setConfirming(true)
            }}
            className="btn-secondary px-3 py-1 text-sm"
          >
            Cancel workflow
          </button>
        )}
        {workflow.cancelled_at !== null && (
          <span className="text-sm text-muted">{`cancelled ${formatTimestamp(workflow.cancelled_at)}`}</span>
        )}
        {workflow.worktree_cleanup !== null && (
          <span className="text-sm text-muted">{`Workflow worktree ${workflow.worktree_cleanup}`}</span>
        )}
        {failedBefore.length > 0 && (
          <span className="text-sm text-muted">{`failed before: ${failedBefore.join(', ')}`}</span>
        )}
        {error !== null && (
          <span role="alert" className="text-sm text-error">
            {error}
          </span>
        )}
        {/* Not gated on `cancellable`: a refusal (`409`) refetches a status
          * that is no longer cancellable, and the dialog must stay open to
          * show it. */}
        {confirming && (
          <ConfirmDialog
            title={`Cancel workflow ${workflow.name}?`}
            message="It can no longer be resumed, retried or taken over; its running steps are stopped first."
            confirmLabel="Cancel workflow"
            dismissLabel="Keep workflow"
            pendingLabel="Cancelling…"
            tone="danger"
            pending={cancel.pending}
            error={cancel.error}
            onConfirm={() => {
              void cancel.onCancel().then((cancelled) => {
                if (cancelled) setConfirming(false)
              })
            }}
            onDismiss={() => setConfirming(false)}
          />
        )}
      </div>
      <p className="mt-1 flex flex-wrap gap-x-6 text-sm text-muted">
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
          {' '}
          <CopyCommand command={cdCommand(workflow.cwd)} label="Copy cd command" />
          {' '}
          <OpenInVsCode path={workflow.cwd} />
        </span>
        {workflow.start !== null && (
          <span title={workflow.start.commit}>
            {`Workflow worktree from ${workflow.start.ref} (${workflow.start.commit.slice(0, 7)})`}
          </span>
        )}
        <span>{`Started ${formatTimestamp(workflow.started_at)}`}</span>
        {workflow.ended_at !== null && <span>{`Ended ${formatTimestamp(workflow.ended_at)}`}</span>}
      </p>
      {workflow.trigger !== null && (
        <p className="mt-1 flex flex-wrap gap-x-6 text-sm text-muted">
          <span>
            {'Launched by trigger '}
            <Link to={triggerPath(workflow.project_id, workflow.trigger.name)} className="underline">
              {workflow.trigger.name}
            </Link>
            {' · key '}
            <span className="font-mono text-xs">{workflow.trigger.key}</span>
            {workflow.trigger.subject !== null && (
              <>
                {' · Subject '}
                {endedWorkflowId === null ? (
                  workflow.trigger.subject
                ) : (
                  <Link to={workflowPath(endedWorkflowId)} className="underline">
                    {workflow.trigger.subject}
                  </Link>
                )}
              </>
            )}
          </span>
        </p>
      )}
      <WorkflowFigures stats={workflow.stats} />
    </header>
  )
}

/** The units of `workflow` that are `failed`: a step that does not repeat
 * by its id, an item of a repeated step as `<step> · <item>`. A cancelled
 * Workflow's badge no longer says it had failed; this does (spec #238). */
function failedUnits(workflow: WorkflowDetail): string[] {
  return workflow.steps.flatMap((row) => {
    if (row.items === null) return row.status === 'failed' ? [row.step.id] : []
    return row.items.filter((item) => item.status === 'failed').map((item) => `${row.step.id} · ${item.id}`)
  })
}

/** One `<dt>`/`<dd>` figure of the header. */
function Figure({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="flex gap-1">
      <dt className="text-muted">{label}</dt>
      <dd>{value}</dd>
    </div>
  )
}

/** This Workflow's figures (milestone 7c, spec #214): Step cost, Rework
 * cost, Elapsed, Active and Waiting time, then the causes of the Waiting
 * time that have some. They come from `WorkflowStats`; nothing is computed
 * here. */
function WorkflowFigures({ stats }: { stats: WorkflowStats }) {
  return (
    <dl className="mt-1 flex flex-wrap gap-x-6 text-sm">
      <Figure label="Step cost" value={<CostText cost={stats.cost} />} />
      <Figure
        label="Rework cost"
        value={stats.rework_cost === null ? NOT_RECORDED : <CostText cost={stats.rework_cost} />}
      />
      <Figure label="Elapsed time" value={formatDurationMs(stats.elapsed_ms)} />
      <Figure label="Active time" value={formatDurationMs(stats.active_ms)} />
      <Figure label="Waiting time" value={formatDurationMs(waitingMs(stats.waiting))} />
      {WAITING_CAUSES.filter(([cause]) => stats.waiting[cause] > 0).map(([cause, label]) => (
        <Figure key={cause} label={label} value={formatDurationMs(stats.waiting[cause])} />
      ))}
    </dl>
  )
}
