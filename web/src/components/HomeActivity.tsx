// The Home's Activity block (milestone 4a, ADR 0034): the Period selector and
// the cards of the figures the server computed for it. Each card says in its
// subtitle the rule that dates it: the calls dated in the Period (Cost,
// Sessions) or the Workflows launched in it (Workflows, Rework cost). The
// read and the Period belong to the page around it (`HomePage`); `null` is a
// first read not answered yet. The browser does no sum: it shows what
// `GET /api/stats` answered.

import type { Activity } from '../bindings/Activity'
import { ACTIVITY_PERIODS, type ActivityPeriod } from '../lib/activityPeriod'
import { formatDurationMs } from '../lib/format'
import { sourceLabel } from '../lib/terminal'
import { NOT_RECORDED, waitingMs } from '../lib/waiting'
import { Choice } from './Choice'
import { CostText } from './CostText'

export interface HomeActivityProps {
  period: ActivityPeriod
  onPeriod: (period: ActivityPeriod) => void
  /** The Activity of the Period; `null` until the first read. */
  activity: Activity | null
  /** Why the route could not be read, if it could not. */
  error: string | null
}

function Card({
  title,
  subtitle,
  children,
}: {
  title: string
  subtitle: string
  children: React.ReactNode
}) {
  return (
    <section aria-label={title} className="rounded border border-neutral-200 p-4">
      <h3 className="text-sm font-medium text-neutral-500">{title}</h3>
      <p className="text-xs text-neutral-400">{subtitle}</p>
      {children}
    </section>
  )
}

function Line({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex justify-between gap-4">
      <dt className="text-neutral-500">{label}</dt>
      <dd>{children}</dd>
    </div>
  )
}

/** A share (`0..=1`) as a percentage with one decimal. */
function formatShare(share: number): string {
  return `${(share * 100).toFixed(1)}%`
}

export function HomeActivity({ period, onPeriod, activity, error }: HomeActivityProps) {
  return (
    <section className="mt-8">
      <div className="flex flex-wrap items-baseline justify-between gap-4">
        <h2 className="text-lg font-semibold">Activity</h2>
        <div className="text-sm">
          <Choice label="Period" options={ACTIVITY_PERIODS} value={period} onChange={onPeriod} />
        </div>
      </div>
      {error !== null ? (
        <p className="mt-3 text-sm text-red-600">Could not load the activity. Retrying…</p>
      ) : activity === null ? (
        <p className="mt-3 text-sm text-neutral-500">Reading the activity…</p>
      ) : (
        <div className="mt-3 grid gap-4 sm:grid-cols-2">
          <Card title="Cost" subtitle="LLM calls dated in the period">
            <p className="mt-2 text-2xl font-semibold">
              <CostText cost={activity.cost.total} />
            </p>
            <dl className="mt-2 space-y-1 text-sm">
              <Line label="In workflows">
                <CostText cost={activity.cost.in_workflow} />
              </Line>
              <Line label="Outside">
                <CostText cost={activity.cost.outside} />
              </Line>
            </dl>
          </Card>
          <Card title="Sessions" subtitle="sessions with an LLM call in the period">
            <p className="mt-2 text-2xl font-semibold">{activity.sessions.total}</p>
            <dl className="mt-2 space-y-1 text-sm">
              {activity.sessions.by_source.map((entry) => (
                <Line key={entry.source} label={sourceLabel(entry.source)}>
                  {entry.sessions}
                </Line>
              ))}
            </dl>
            <dl className="mt-2 space-y-1 border-t border-neutral-100 pt-2 text-sm">
              <Line label="In a workflow">{activity.sessions.in_workflow}</Line>
              <Line label="Launched">{activity.sessions.launched}</Line>
              <Line label="Only observed">{activity.sessions.observed}</Line>
            </dl>
          </Card>
          <Card title="Workflows" subtitle="Workflows launched in the period">
            <p className="mt-2 text-2xl font-semibold">{activity.workflows.launched}</p>
            <dl className="mt-2 space-y-1 text-sm">
              <Line label="Done">{activity.workflows.done}</Line>
              <Line label="Failed">{activity.workflows.failed}</Line>
              <Line label="Cancelled">{activity.workflows.cancelled}</Line>
              <Line label="In progress">{activity.workflows.in_progress}</Line>
            </dl>
            <dl className="mt-2 space-y-1 border-t border-neutral-100 pt-2 text-sm">
              <Line label="Active time">{formatDurationMs(activity.workflows.active_ms)}</Line>
              <Line label="Waiting time">
                {formatDurationMs(waitingMs(activity.workflows.waiting))}
              </Line>
            </dl>
          </Card>
          <Card title="Rework cost" subtitle="Workflows launched in the period">
            <p className="mt-2 text-2xl font-semibold">
              {activity.rework.cost === null ? NOT_RECORDED : <CostText cost={activity.rework.cost} />}
            </p>
            {activity.rework.share !== null && (
              <p className="mt-1 text-sm">{`${formatShare(activity.rework.share)} of their Step cost`}</p>
            )}
            <dl className="mt-2 space-y-1 text-sm">
              <Line label="Step cost">
                <CostText cost={activity.rework.step_cost} />
              </Line>
            </dl>
          </Card>
        </div>
      )}
    </section>
  )
}
