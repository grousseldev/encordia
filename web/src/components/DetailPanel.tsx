// The session page's side panel (spec #46/#49): two tabs. Details (the
// default) is an agent's full detail when one is selected, else the session
// summary and its parse issues; Diff (spec #298) is the Directory diff of
// the session's working tree. Its width is the user's to change
// (`ResizablePanel`, spec #189).

import type { ReactNode } from 'react'
import type { Agent } from '../bindings/Agent'
import type { Cost } from '../bindings/Cost'
import type { Session } from '../bindings/Session'
import type { SessionDetail } from '../bindings/SessionDetail'
import {
  agentLabel,
  formatAgentId,
  formatDuration,
  formatDurationMs,
  formatTimestamp,
  formatTokens,
} from '../lib/format'
import { SESSION_PANEL_TABS, type SessionPanelTab } from '../lib/sessionPanelTab'
import { sessionTimeRange } from '../lib/sessionUsage'
import type { LoadedDirectoryDiff } from '../lib/useDirectoryDiff'
import { ContextGauge } from './ContextGauge'
import { CostText } from './CostText'
import { DirectoryDiffTab } from './DirectoryDiffTab'
import type { LoadBlob } from './MarkdownPreviewDialog'
import { ResizablePanel } from './ResizablePanel'
import { Tabs } from './Tabs'
import { Timeline, type TimelineQueryState } from './Timeline'

export interface DetailPanelProps {
  session: Session
  agentCosts: SessionDetail['agent_costs']
  agentStats: SessionDetail['agent_stats']
  agentContextWindows: SessionDetail['agent_context_windows']
  totalCost: Cost
  sourceName: string
  selectedAgent: Agent | null
  timeline: TimelineQueryState
  onSelectAgent: (agentId: string | null) => void
  /** The tab shown and its change (the page keeps it in the URL, `?tab=`). */
  tab: SessionPanelTab
  onSelectTab: (tab: SessionPanelTab) => void
  /** The Diff tab's Directory diff, loaded while the tab is displayed. */
  diff: LoadedDirectoryDiff
  /** Reads a blob of the session's directory, for the Diff tab's Preview. */
  loadBlob?: LoadBlob
}

export function DetailPanel({
  session,
  agentCosts,
  agentStats,
  agentContextWindows,
  totalCost,
  sourceName,
  selectedAgent,
  timeline,
  onSelectAgent,
  tab,
  onSelectTab,
  diff,
  loadBlob,
}: DetailPanelProps) {
  return (
    <ResizablePanel
      kind="session"
      defaultClassName="w-96 min-w-96"
      minWidth={384}
      className="overflow-y-auto border-l border-neutral-200 p-4 text-sm"
    >
      <Tabs tabs={SESSION_PANEL_TABS} value={tab} onChange={onSelectTab} />
      {tab === 'diff' ? (
        <DirectoryDiffTab diff={diff} loadBlob={loadBlob} />
      ) : (
        <div className="mt-4">
          {selectedAgent ? (
            <AgentDetail
              session={session}
              agentCosts={agentCosts}
              agentStats={agentStats}
              agentContextWindows={agentContextWindows}
              agent={selectedAgent}
              timeline={timeline}
              onSelectAgent={onSelectAgent}
            />
          ) : (
            <SessionSummary session={session} totalCost={totalCost} sourceName={sourceName} />
          )}
        </div>
      )}
    </ResizablePanel>
  )
}

function AgentDetail({
  session,
  agentCosts,
  agentStats,
  agentContextWindows,
  agent,
  timeline,
  onSelectAgent,
}: {
  session: Session
  agentCosts: SessionDetail['agent_costs']
  agentStats: SessionDetail['agent_stats']
  agentContextWindows: SessionDetail['agent_context_windows']
  agent: Agent
  timeline: TimelineQueryState
  onSelectAgent: (agentId: string | null) => void
}) {
  const parent = session.agents.find((candidate) => candidate.id === agent.parent_id) ?? null
  const stats = agentStats[agent.id] as SessionDetail['agent_stats'][string] | undefined

  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-base font-semibold">{agentLabel(agent)}</h2>
        <Field label="Description" value={agent.description ?? '?'} />
        <Field label="Agent type" value={agent.agent_type ?? '?'} />
        <Field label="Agent id" value={agent.id} mono />
        <Field
          label="Parent"
          value={parent ? `${agentLabel(parent)} (${formatAgentId(parent.id)})` : '?'}
        />
        <Field label="Spawning tool call" value={describeSpawningToolCall(agent, parent)} />
      </div>

      <div>
        <Field label="Model" value={agent.model ?? '?'} />
        <Field label="Provider" value={agent.provider ?? '?'} />
        <Field label="Start" value={formatTimestamp(agent.started_at)} />
        <Field label="End" value={formatTimestamp(agent.ended_at)} />
        {stats ? (
          <Field
            label="Active"
            value={`${formatDurationMs(stats.active_ms)} (span ${formatDurationMs(stats.span_ms)})`}
          />
        ) : (
          <Field label="Duration" value={formatDuration(agent.started_at, agent.ended_at)} />
        )}
      </div>

      <div>
        <Field label="Input tokens" value={formatTokens(agent.usage.input)} />
        <Field label="Output tokens" value={formatTokens(agent.usage.output)} />
        <Field label="Cache read tokens" value={formatTokens(agent.usage.cache_read)} />
        <Field label="Cache write tokens" value={formatTokens(agent.usage.cache_write)} />
        <Field label="LLM calls" value={`${agent.llm_calls}`} />
        <Field label="Cost" value={<CostText cost={agentCosts[agent.id]} />} />
        {agent.context && (
          <dl>
            <ContextGauge context={agent.context} contextWindow={agentContextWindows[agent.id]} />
          </dl>
        )}
      </div>

      <div>
        <h3 className="font-medium">Timeline</h3>
        {timeline.isPending && <p className="mt-2 text-neutral-500">Loading timeline…</p>}
        {timeline.isError && (
          <p className="mt-2 text-red-600">Could not load the timeline. Retrying…</p>
        )}
        {timeline.result?.found && (
          // Keyed by agent: selecting another agent starts a fresh
          // Timeline, every entry collapsed and cut again, instead of
          // reusing the previous agent's open entries by position.
          <Timeline
            key={agent.id}
            entries={timeline.result.timeline.timeline}
            session={session}
            agentId={agent.id}
            onSelectAgent={onSelectAgent}
          />
        )}
      </div>
    </div>
  )
}

function SessionSummary({
  session,
  totalCost,
  sourceName,
}: {
  session: Session
  totalCost: Cost
  sourceName: string
}) {
  const { startedAt, endedAt } = sessionTimeRange(session.agents)

  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-base font-semibold">Session</h2>
        <Field label="Source" value={sourceName} />
        <Field label="Working directory" value={session.cwd ?? '?'} />
        <Field label="Start" value={formatTimestamp(startedAt)} />
        <Field label="Duration" value={formatDuration(startedAt, endedAt)} />
        <Field label="Total cost" value={<CostText cost={totalCost} />} />
        <Field label="Agents" value={`${session.agents.length}`} />
      </div>

      {session.issues.length > 0 && (
        <div>
          <h3 className="font-medium">Parse issues</h3>
          <ul className="mt-2 flex flex-col gap-2">
            {session.issues.map((issue, index) => (
              <li key={index} className="text-neutral-600">
                <div className="font-mono text-xs text-neutral-500">
                  {issue.file}:{issue.line}
                </div>
                <p>{issue.message}</p>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}

function Field({ label, value, mono }: { label: string; value: ReactNode; mono?: boolean }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-neutral-100 py-1">
      <span className="shrink-0 text-neutral-500">{label}</span>
      <span className={mono ? 'break-all text-right font-mono text-xs' : 'truncate text-right'}>
        {value}
      </span>
    </div>
  )
}

/** The tool call (in the parent's own tool calls) that spawned this agent:
 * its name and id when found, else the raw id `spawned_by_tool_call`
 * carries, else `?` when the agent records none. Not clickable in 3a. */
function describeSpawningToolCall(agent: Agent, parent: Agent | null): string {
  if (!agent.spawned_by_tool_call) return '?'
  const match = parent?.tool_calls.find((call) => call.id === agent.spawned_by_tool_call)
  return match ? `${match.name} (${match.id})` : agent.spawned_by_tool_call
}
