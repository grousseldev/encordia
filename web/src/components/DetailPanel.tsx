// The session page's side panel (spec #46/#49): an agent's full detail
// when one is selected, else the session summary and its parse issues.

import type { Agent } from '../bindings/Agent'
import type { Cost } from '../bindings/Cost'
import type { Session } from '../bindings/Session'
import type { SessionDetail } from '../bindings/SessionDetail'
import {
  agentLabel,
  formatAgentId,
  formatCost,
  formatDuration,
  formatTimestamp,
  formatTokens,
} from '../lib/format'
import { Timeline, type TimelineQueryState } from './Timeline'

export interface DetailPanelProps {
  session: Session
  agentCosts: SessionDetail['agent_costs']
  totalCost: Cost
  sourceName: string
  selectedAgent: Agent | null
  timeline: TimelineQueryState
  onSelectAgent: (agentId: string | null) => void
}

export function DetailPanel({
  session,
  agentCosts,
  totalCost,
  sourceName,
  selectedAgent,
  timeline,
  onSelectAgent,
}: DetailPanelProps) {
  return (
    <aside className="w-96 shrink-0 overflow-y-auto border-l border-neutral-200 p-4 text-sm">
      {selectedAgent ? (
        <AgentDetail
          session={session}
          agentCosts={agentCosts}
          agent={selectedAgent}
          timeline={timeline}
          onSelectAgent={onSelectAgent}
        />
      ) : (
        <SessionSummary session={session} totalCost={totalCost} sourceName={sourceName} />
      )}
    </aside>
  )
}

function AgentDetail({
  session,
  agentCosts,
  agent,
  timeline,
  onSelectAgent,
}: {
  session: Session
  agentCosts: SessionDetail['agent_costs']
  agent: Agent
  timeline: TimelineQueryState
  onSelectAgent: (agentId: string | null) => void
}) {
  const parent = session.agents.find((candidate) => candidate.id === agent.parent_id) ?? null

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
        <Field label="Duration" value={formatDuration(agent.started_at, agent.ended_at)} />
      </div>

      <div>
        <Field label="Input tokens" value={formatTokens(agent.usage.input)} />
        <Field label="Output tokens" value={formatTokens(agent.usage.output)} />
        <Field label="Cache read tokens" value={formatTokens(agent.usage.cache_read)} />
        <Field label="Cache write tokens" value={formatTokens(agent.usage.cache_write)} />
        <Field label="LLM calls" value={`${agent.llm_calls}`} />
        <Field label="Cost" value={formatCost(agentCosts[agent.id])} />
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
        <Field label="Total cost" value={formatCost(totalCost)} />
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

function Field({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex items-baseline justify-between gap-2 border-b border-neutral-100 py-1">
      <span className="shrink-0 text-neutral-500">{label}</span>
      <span className={mono ? 'break-all text-right font-mono text-xs' : 'truncate text-right'}>
        {value}
      </span>
    </div>
  )
}

/** Earliest agent start / latest agent end, the same definition as the
 * session list row (`crates/vibetrace/src/archive.rs`'s `SessionSummary`,
 * spec #39). */
function sessionTimeRange(agents: Agent[]): { startedAt: string | null; endedAt: string | null } {
  let startedAt: string | null = null
  let startedAtMs = Infinity
  let endedAt: string | null = null
  let endedAtMs = -Infinity
  for (const agent of agents) {
    if (agent.started_at) {
      const ms = new Date(agent.started_at).getTime()
      if (ms < startedAtMs) {
        startedAtMs = ms
        startedAt = agent.started_at
      }
    }
    if (agent.ended_at) {
      const ms = new Date(agent.ended_at).getTime()
      if (ms > endedAtMs) {
        endedAtMs = ms
        endedAt = agent.ended_at
      }
    }
  }
  return { startedAt, endedAt }
}

/** The tool call (in the parent's own tool calls) that spawned this agent:
 * its name and id when found, else the raw id `spawned_by_tool_call`
 * carries, else `?` when the agent records none. Not clickable in 3a. */
function describeSpawningToolCall(agent: Agent, parent: Agent | null): string {
  if (!agent.spawned_by_tool_call) return '?'
  const match = parent?.tool_calls.find((call) => call.id === agent.spawned_by_tool_call)
  return match ? `${match.name} (${match.id})` : agent.spawned_by_tool_call
}
