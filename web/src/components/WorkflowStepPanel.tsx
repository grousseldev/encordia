// The Workflow page's side panel (milestone 6, spec #97), in four tabs.
// Overview: what a run recorded for one step: its status, dates, session
// link, failure reason and deliverable, for a step waiting for its gate the
// gate to approve or refuse it, and the actions on its Terminal (milestone
// 6b, spec #109). For an item of a repeated step (`itemId`, spec #123) the
// panel shows the item's own status, dates, prompt, session, failure and
// deliverable, and its own gate and actions, read from the item's row
// whichever item it is (spec #138): a repeated step has none of its own. The
// "Context window" gauge of the main agent of the current session (spec #283,
// `MainContextGauge`) follows the Session row, live, whatever the status; a
// repeated step shown without an item has none. A
// parallel item also shows its branch and worktree and, once done, how it
// was merged (its worktree and branch then removed), and its Conflict
// resolution (state, sha, files) when its merge conflicted. The sessions a step or item
// ran before its current one (replaced by a Retry or a Resume, spec #123)
// are listed, each linking to its page. Session: the thread (Timeline) of
// the main agent of its current session, as the session page shows it,
// live while it runs, autonomous or not. Usage (spec #153): what that
// session used so far (cost, elapsed time, tokens, LLM calls, agents), the
// Terminal's Usage fields (`SessionUsage`; the gauge is in the Overview
// tab), live; the elapsed time ticks while the step or item, or its
// Terminal, runs. Diff (spec #177): what the
// step or item changed in its directory (`DiffTab`); a repeated step shown
// without an item has none of its own. The step's input (the text the user
// gave at launch, shown on the step's and each of its items' panels), the
// prompt and the failure are
// text a Source or a model wrote: rendered as plain text (React escapes
// it), never as HTML. The deliverable and the Timeline's Prompts and
// Replies are rendered as Markdown, raw HTML in them shown as text. The
// panel's width is the user's to change (`ResizablePanel`, spec #189).

import type { ReactNode } from 'react'
import { Link, useNavigate } from 'react-router'
import type { StepStatus } from '../bindings/StepStatus'
import type { UnitStats } from '../bindings/UnitStats'
import type { WorkflowEarlierSession } from '../bindings/WorkflowEarlierSession'
import type { WorkflowItemConflictResolution } from '../bindings/WorkflowItemConflictResolution'
import type { WorkflowItemMerge } from '../bindings/WorkflowItemMerge'
import type { WorkflowItemRow } from '../bindings/WorkflowItemRow'
import type { WorkflowSession } from '../bindings/WorkflowSession'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { formatTimestamp, sessionPath } from '../lib/format'
import { ownUnit, runningStepTerminal, type OwnUnit } from '../lib/stepActions'
import { STEP_PANEL_TABS, type StepPanelTab } from '../lib/stepPanelTab'
import type { MainTimeline } from '../lib/useMainTimeline'
import type { LoadedStepDiff } from '../lib/useStepDiff'
import { ContextCurve } from './ContextCurve'
import { MainContextGauge } from './ContextGauge'
import { DiffTab } from './DiffTab'
import { MarkdownText } from './MarkdownText'
import type { LoadBlob } from './MarkdownPreviewDialog'
import { ResizablePanel } from './ResizablePanel'
import { SessionUsage } from './SessionUsage'
import { StatusBadge } from './StatusBadge'
import { StepCost } from './StepCost'
import { StepActions, type StepActionsProps } from './StepActions'
import { StepGate, type StepGateProps } from './StepGate'
import { Tabs } from './Tabs'
import { Timeline } from './Timeline'

export interface WorkflowStepPanelProps {
  row: WorkflowStepRow
  /** The item of the repeated step `row` to show, if any; an id the step has
   * no item for shows the step. */
  itemId?: string | null
  /** What the gate of a step waiting for its gate does; unused otherwise. */
  gate: StepGateProps
  /** What the Terminal actions do. */
  actions: StepActionsProps
  /** The tab shown, Overview by default, and its change (the page keeps it
   * in the URL, `?tab=`). */
  tab?: StepPanelTab
  onSelectTab?: (tab: StepPanelTab) => void
  /** The Session tab's Timeline: the main agent's of the shown step's or
   * item's current session, loaded by the page while the tab is open. */
  timeline?: MainTimeline
  /** The Diff tab's Step diff: the shown step's or item's, loaded by the
   * page while the tab is open. */
  diff?: LoadedStepDiff
  /** Reads a file of the Diff tab by its blob id, for the Markdown preview;
   * without it the tab offers none. */
  loadBlob?: LoadBlob
}

/** What the panel shows of a step, or of one of its items. */
interface Unit {
  /** The item shown; `null` for a step. */
  itemId: string | null
  title: string
  status: StepStatus
  takenOverAt: string | null
  /** The Step warning (spec #270); `null` when there is none. */
  warning: string | null
  startedAt: string | null
  endedAt: string | null
  session: WorkflowSession | null
  /** The Step cost figures; `null` until the unit first starts. */
  stats: UnitStats | null
  failure: string | null
  deliverable: string | null
  /** The item's prompt; `null` for a step. */
  prompt: string | null
  /** Where a parallel item works; `null` for a step and for an item without. */
  worktree: string | null
  branch: string | null
  /** How a done parallel item was merged; `null` for a step and any other
   * item. Once it is set, its worktree and branch are removed. */
  merge: WorkflowItemMerge | null
  /** The merge conflict an item recorded; `null` for a step and any item
   * without one. It stays once the item is done. */
  conflict: WorkflowItemConflictResolution | null
  /** The sessions it ran before its current one. */
  earlierSessions: WorkflowEarlierSession[]
  /** Whose gate and actions the panel offers: the step's, or the item's own;
   * `null` for a repeated step, which has none. */
  acting: OwnUnit | null
}

function unitOf(row: WorkflowStepRow, itemId: string | null): Unit {
  const item = itemId === null ? undefined : row.items?.find((candidate) => candidate.id === itemId)
  const acting = ownUnit(row, item?.id ?? null)
  if (item === undefined) {
    return {
      itemId: null,
      title: row.step.id,
      status: row.status,
      takenOverAt: row.taken_over_at,
      warning: row.warning,
      startedAt: row.started_at,
      endedAt: row.ended_at,
      session: acting?.session ?? null,
      stats: row.stats,
      failure: row.failure,
      deliverable: row.deliverable,
      prompt: null,
      worktree: null,
      branch: null,
      merge: null,
      conflict: null,
      earlierSessions: row.earlier_sessions,
      acting,
    }
  }
  return {
    itemId: item.id,
    title: `${row.step.id} · ${item.id}`,
    status: item.status,
    takenOverAt: item.taken_over_at,
    warning: item.warning,
    startedAt: item.started_at,
    endedAt: item.ended_at,
    session: item.session,
    stats: item.stats,
    failure: item.failure,
    deliverable: item.deliverable,
    prompt: item.prompt,
    worktree: item.worktree,
    branch: item.branch,
    merge: item.merge,
    conflict: item.conflict_resolution,
    earlierSessions: item.earlier_sessions,
    acting,
  }
}

export function WorkflowStepPanel({
  row,
  itemId = null,
  gate,
  actions,
  tab = 'overview',
  onSelectTab = () => {},
  timeline = { status: 'loading' },
  diff = { status: 'loading' },
  loadBlob,
}: WorkflowStepPanelProps) {
  const unit = unitOf(row, itemId)
  return (
    <ResizablePanel
      kind="workflow"
      defaultClassName="w-[40%] min-w-96"
      minWidth={384}
      className="overflow-y-auto border-l border-border bg-surface p-4 text-sm"
    >
      <h2 className="font-display text-base font-semibold">{unit.title}</h2>
      <Tabs tabs={STEP_PANEL_TABS} value={tab} onChange={onSelectTab} className="mt-2" />
      {tab === 'session' ? (
        <SessionTab session={unit.session} timeline={timeline} />
      ) : tab === 'usage' ? (
        <UsageTab
          session={unit.session}
          stats={unit.stats}
          items={unit.itemId === null ? row.items : null}
          running={unit.status === 'running' || runningStepTerminal(row, unit.itemId) !== null}
        />
      ) : tab === 'diff' ? (
        unit.acting === null ? (
          // A repeated step has no diff of its own: it lives on its items.
          <p className="mt-4 text-muted">
            {row.items === null ? 'No items yet.' : 'Select an item to see its diff.'}
          </p>
        ) : (
          <DiffTab diff={diff} loadBlob={loadBlob} />
        )
      ) : (
        <Overview row={row} unit={unit} gate={gate} actions={actions} />
      )}
    </ResizablePanel>
  )
}

/** The Overview tab: what the run recorded for the step or item, its gate
 * and its actions. */
function Overview({
  row,
  unit,
  gate,
  actions,
}: {
  row: WorkflowStepRow
  unit: Unit
  gate: StepGateProps
  actions: StepActionsProps
}) {
  // A merged item's worktree and branch are removed right after its merge.
  const removed = unit.merge === null ? '' : ' (removed)'
  return (
    <>
      <div className="mt-2">
        <Field label="Status">
          <span className="flex items-center justify-end gap-1">
            <StatusBadge status={unit.status} />
            {unit.takenOverAt !== null && (
              <span className="rounded bg-info/15 px-1.5 py-0.5 text-xs font-medium text-info">
                taken over
              </span>
            )}
          </span>
        </Field>
        <Field label="Started">{formatDate(unit.startedAt)}</Field>
        <Field label="Ended">{formatDate(unit.endedAt)}</Field>
        {unit.warning !== null && <Field label="Warning">{unit.warning}</Field>}
        <Field label="Session">
          {unit.session === null ? (
            <span className="text-muted">No session yet</span>
          ) : (
            <Link
              to={sessionPath(unit.session.source, unit.session.session_id)}
              className="underline"
            >
              Open the session
            </Link>
          )}
        </Field>
        {unit.session !== null && (
          <MainContextGauge source={unit.session.source} sessionId={unit.session.session_id} />
        )}
        {unit.branch !== null && (
          <Field label="Branch">
            <span className="font-mono text-xs">{`${unit.branch}${removed}`}</span>
          </Field>
        )}
        {unit.worktree !== null && (
          <Field label="Worktree">
            <span className="font-mono text-xs">{`${unit.worktree}${removed}`}</span>
          </Field>
        )}
        {unit.merge !== null && (
          <Field label="Merge">
            {unit.merge.state === 'merged' ? (
              <span>
                Merged as{' '}
                <span className="font-mono text-xs" title={unit.merge.commit}>
                  {unit.merge.commit.slice(0, 7)}
                </span>
              </span>
            ) : (
              <span>Nothing to merge (no commit)</span>
            )}
          </Field>
        )}
        {unit.conflict !== null && (
          <Field label="Conflict resolution">
            <div>
              <span>{unit.conflict.state}</span>{' '}
              <span className="font-mono text-xs" title={unit.conflict.commit}>
                {unit.conflict.commit.slice(0, 7)}
              </span>
              <ul className="font-mono text-xs">
                {unit.conflict.files.map((file) => (
                  <li key={file}>{file}</li>
                ))}
              </ul>
            </div>
          </Field>
        )}
      </div>
      {row.input !== null && (
        // The text the user gave at launch: shown in full, never rendered.
        <>
          <h3 className="font-display mt-4 font-medium">Input</h3>
          <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-surface-2 p-2 font-mono text-xs">
            {row.input}
          </pre>
        </>
      )}
      {unit.prompt !== null && (
        <>
          <h3 className="font-display mt-4 font-medium">Prompt</h3>
          <pre className="mt-2 whitespace-pre-wrap break-words rounded bg-surface-2 p-2 font-mono text-xs">
            {unit.prompt}
          </pre>
        </>
      )}
      {unit.failure !== null &&
        (unit.takenOverAt === null ? (
          <>
            <h3 className="font-display mt-4 font-medium text-error">Failure</h3>
            <p className="mt-2 break-words text-error">{unit.failure}</p>
          </>
        ) : (
          // The Archive keeps the reason of a failure the user then took
          // over: history, not a current error.
          <p className="mt-4 break-words text-muted">
            {`Failed before takeover: ${unit.failure}`}
          </p>
        ))}
      <h3 className="font-display mt-4 font-medium">Deliverable</h3>
      {unit.deliverable === null ? (
        <p className="mt-2 text-muted">No deliverable yet.</p>
      ) : (
        <MarkdownText text={unit.deliverable} className="mt-2 rounded bg-surface-2 p-2" />
      )}
      <EarlierSessions sessions={unit.earlierSessions} />
      {unit.acting !== null && <StepActions unit={unit.acting} {...actions} />}
      {unit.acting?.waiting_for === 'gate' && (
        // A new deliverable (the refusal was taken into account) or another
        // step or item starts a fresh form: the old comment is not asked again.
        <StepGate key={`${row.step.id}\n${unit.itemId}\n${unit.deliverable}`} {...gate} />
      )}
    </>
  )
}

/** The Session tab: the Timeline of the main agent of the step's (or
 * item's) current session, live while it runs (`live.ts` refreshes the
 * session on screen), with a link to the full session page, where its agent
 * graph and subagents are. A subagent named in the Timeline opens there. */
function SessionTab({
  session,
  timeline,
}: {
  session: WorkflowSession | null
  timeline: MainTimeline
}) {
  const navigate = useNavigate()
  if (session === null) return <p className="mt-4 text-muted">No session yet.</p>
  const path = sessionPath(session.source, session.session_id)
  return (
    <div className="mt-4">
      <Link to={path} className="underline">
        Open the full session
      </Link>
      {timeline.status === 'loading' && (
        <p className="mt-2 text-muted">Loading the session…</p>
      )}
      {timeline.status === 'error' && (
        <p className="mt-2 text-error">Could not load the session. Retrying…</p>
      )}
      {timeline.status === 'missing' && (
        <p className="mt-2 text-muted">
          The session is not in the Archive yet: it shows here once it is indexed.
        </p>
      )}
      {timeline.status === 'ready' && (
        // Keyed by session: another step or item starts a fresh Timeline,
        // every entry collapsed again.
        <Timeline
          key={path}
          entries={timeline.entries}
          session={timeline.session}
          agentId={timeline.agentId}
          onSelectAgent={(agentId) => navigate(`${path}?agent=${encodeURIComponent(agentId)}`)}
        />
      )}
    </div>
  )
}

/** The Usage tab: the Step cost of the step or item over every session it
 * ran (`stats`, with the detail per item for a repeated step shown without
 * an item), then what its current session used so far, summed over its
 * agents. Live: `live.ts` refreshes the session on screen, and the elapsed
 * time ticks while `running`. */
function UsageTab({
  session,
  stats,
  items,
  running,
}: {
  session: WorkflowSession | null
  stats: UnitStats | null
  items: WorkflowItemRow[] | null
  running: boolean
}) {
  if (session === null && stats === null) {
    return <p className="mt-4 text-muted">No session yet.</p>
  }
  return (
    <>
      {stats !== null && <StepCost stats={stats} items={items ?? undefined} />}
      {session !== null && (
        <>
          {stats !== null && <h3 className="font-display mt-4 font-medium">Current session</h3>}
          <SessionUsage source={session.source} sessionId={session.session_id} running={running} />
          <ContextCurve
            key={session.session_id}
            source={session.source}
            sessionId={session.session_id}
            peakContext={stats?.peak_context ?? null}
          />
        </>
      )}
    </>
  )
}

/** The sessions a step or item ran before its current one, oldest first as
 * the server lists them: the session's page, when a Retry or a Resume
 * replaced it and, for a Retry, the failure it replaced (plain text). */
function EarlierSessions({ sessions }: { sessions: WorkflowEarlierSession[] }) {
  if (sessions.length === 0) return null
  return (
    <>
      <h3 className="font-display mt-4 font-medium">Earlier sessions</h3>
      <ul className="mt-2 space-y-2">
        {sessions.map((earlier) => (
          <li key={`${earlier.session.source}/${earlier.session.session_id}`}>
            <Link
              to={sessionPath(earlier.session.source, earlier.session.session_id)}
              className="underline"
            >
              Open the session
            </Link>
            <span className="text-muted">
              {` · replaced by ${earlier.replaced_by} ${formatTimestamp(earlier.replaced_at)}`}
            </span>
            {earlier.failure !== null && (
              <p className="mt-1 break-words text-muted">{`Failure: ${earlier.failure}`}</p>
            )}
          </li>
        ))}
      </ul>
    </>
  )
}

/** A date, or a dash for a step that has not started or ended. */
function formatDate(value: string | null): string {
  return value === null ? '—' : formatTimestamp(value)
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-border py-1">
      <span className="shrink-0 text-muted">{label}</span>
      <span className="break-words text-right">{children}</span>
    </div>
  )
}
