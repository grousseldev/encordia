// The agent's Timeline (spec #54/#59): every Prompt, Reply, thinking,
// Tool call and compaction summary, in session file order. Pure and
// presentational: it takes an already-loaded entry list (the loading,
// error, empty and 404 states live in `DetailPanel`, next to its fetch),
// so it renders the same from a real query result or a hand-written list
// in a test.

import { useState } from 'react'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import type { AgentTimelineResult } from '../lib/api'
import { agentLabel, formatTimestamp } from '../lib/format'
import {
  BUBBLE_LIMITS,
  SHORT_LIMITS,
  TOOL_LIMITS,
  cutForDisplay,
  formatArguments,
  isSubagent,
  promptLabel,
  replyLabel,
  spawnedSubagents,
  summarizeArguments,
  type CutLimits,
} from '../lib/timeline'
import { MarkdownText } from './MarkdownText'

/** The subset of a `useQuery(fetchAgentTimeline(...))` result `DetailPanel`
 * needs to render loading, error and loaded states, kept separate from
 * TanStack Query's own result type so this component stays decoupled
 * from it (only `DetailPanel`'s fetch depends on react-query). */
export interface TimelineQueryState {
  isPending: boolean
  isError: boolean
  result: AgentTimelineResult | undefined
}

export interface TimelineProps {
  entries: TimelineEntry[]
  /** The session the entries belong to, to resolve spawned subagents and
   * their labels. */
  session: Session
  /** Id of the agent this Timeline belongs to: a Tool call's spawned
   * subagents are the session's agents with this `parent_id`. */
  agentId: string
  /** Selects a subagent exactly like clicking its graph node (`replace`,
   * no new history entry): `SessionPage`'s `selectAgent`. */
  onSelectAgent: (agentId: string) => void
}

export function Timeline({ entries, session, agentId, onSelectAgent }: TimelineProps) {
  if (entries.length === 0) {
    return <p className="mt-2 text-muted">No timeline entry.</p>
  }

  const agent = session.agents.find((candidate) => candidate.id === agentId)
  const parent = agent?.parent_id ? session.agents.find((candidate) => candidate.id === agent.parent_id) : undefined

  return (
    <ul className="mt-2 flex flex-col gap-2">
      {entries.map((entry, index) => (
        // Entries have no stable id of their own (only a Tool call
        // carries one): the list itself never reorders or is filtered,
        // so the index is a safe key.
        <li key={index}>
          <TimelineEntryView
            entry={entry}
            session={session}
            agentId={agentId}
            agent={agent}
            parent={parent}
            onSelectAgent={onSelectAgent}
          />
        </li>
      ))}
    </ul>
  )
}

function TimelineEntryView({
  entry,
  session,
  agentId,
  agent,
  parent,
  onSelectAgent,
}: {
  entry: TimelineEntry
  session: Session
  agentId: string
  /** The agent this Timeline belongs to, `undefined` when not in `session`. */
  agent: Agent | undefined
  /** Its parent, `undefined` for the main agent or a parent not in `session`. */
  parent: Agent | undefined
  onSelectAgent: (agentId: string) => void
}) {
  const subagent = isSubagent(agent)

  switch (entry.kind) {
    case 'prompt':
      return (
        <Bubble
          side="right"
          label={promptLabel(agent, parent)}
          timestamp={entry.timestamp}
          text={entry.text}
          tone={subagent ? 'bg-info/20' : 'bg-accent/20'}
        />
      )
    case 'reply':
      return (
        <Bubble
          side="left"
          label={agent ? replyLabel(agent) : 'Reply'}
          timestamp={entry.timestamp}
          text={entry.text}
          tone={subagent ? 'bg-surface-2 border-l-2 border-info' : 'bg-surface-2'}
        />
      )
    case 'thinking':
      return <ThinkingEntry timestamp={entry.timestamp} text={entry.text} />
    case 'tool_call':
      return (
        <ToolCallEntry entry={entry} session={session} agentId={agentId} onSelectAgent={onSelectAgent} />
      )
    case 'compaction_summary':
      return <CompactionEntry timestamp={entry.timestamp} text={entry.text} />
  }
}

/** Side-dependent classes of a bubble: its alignment, the flattened corner
 * and a small triangle tail (`bg-inherit` copies the bubble's background). */
const BUBBLE_SIDE = {
  right:
    "ml-auto mr-2 rounded-br-none after:absolute after:bottom-0 after:-right-2 after:h-3 after:w-2 after:bg-inherit after:content-[''] after:[clip-path:polygon(0_0,0_100%,100%_100%)]",
  left: "mr-auto ml-2 rounded-bl-none after:absolute after:bottom-0 after:-left-2 after:h-3 after:w-2 after:bg-inherit after:content-[''] after:[clip-path:polygon(100%_0,0_100%,100%_100%)]",
} as const

function Bubble({
  side,
  label,
  timestamp,
  text,
  tone,
}: {
  side: 'left' | 'right'
  label: string
  timestamp: string | null
  text: string
  tone: string
}) {
  return (
    <div className={`relative w-[92%] rounded-xl px-3 py-2 ${tone} ${BUBBLE_SIDE[side]}`}>
      <div className="text-xs text-muted">
        {label} · {formatTimestamp(timestamp)}
      </div>
      <Cuttable text={text} markdown limits={BUBBLE_LIMITS} />
    </div>
  )
}

function ThinkingEntry({ timestamp, text }: { timestamp: string | null; text: string }) {
  return (
    <div className="border-l-2 border-info/60 pl-2 text-sm italic text-text/80">
      <div className="text-xs not-italic text-muted">Thinking · {formatTimestamp(timestamp)}</div>
      <Cuttable text={text} limits={SHORT_LIMITS} />
    </div>
  )
}

function CompactionEntry({ timestamp, text }: { timestamp: string | null; text: string }) {
  return (
    <div>
      <div className="text-center text-xs text-muted">
        ── Compaction summary · {formatTimestamp(timestamp)} ──
      </div>
      <div className="mt-1 rounded-xl bg-warning/20 p-2 text-sm">
        <Cuttable text={text} limits={SHORT_LIMITS} />
      </div>
    </div>
  )
}

function ToolCallEntry({
  entry,
  session,
  agentId,
  onSelectAgent,
}: {
  entry: Extract<TimelineEntry, { kind: 'tool_call' }>
  session: Session
  agentId: string
  onSelectAgent: (agentId: string) => void
}) {
  const subagents = spawnedSubagents(session, agentId, entry.id)
  const summary = summarizeArguments(entry.arguments)

  return (
    <div className="py-1">
      <details>
        <summary className="flex cursor-pointer items-baseline gap-2 font-mono text-xs">
          <span className="shrink-0 font-medium text-text">{entry.name}</span>
          {summary && (
            <span className="min-w-0 flex-1 truncate text-muted" title={summary.full}>
              {summary.text}
            </span>
          )}
          <span className="ml-auto flex shrink-0 items-center gap-2">
            {entry.result?.is_error && (
              <span className="rounded bg-error/15 px-1.5 py-0.5 text-error">error</span>
            )}
            {entry.result && !entry.result.is_error && <span className="text-muted">✓</span>}
            {entry.result === null && (
              <span className="rounded bg-surface-2 px-1.5 py-0.5 text-muted">no result</span>
            )}
            <span className="text-muted">{formatTimestamp(entry.timestamp)}</span>
          </span>
        </summary>
        <div className="mt-1 flex flex-col gap-2">
          <div>
            <div className="text-xs font-medium text-muted">Arguments</div>
            <Cuttable text={formatArguments(entry.arguments)} mono />
          </div>
          {entry.result && (
            <div>
              <div className="text-xs font-medium text-muted">Result</div>
              <div className={entry.result.is_error ? 'text-error' : undefined}>
                <Cuttable text={entry.result.content} mono />
              </div>
            </div>
          )}
        </div>
      </details>
      {subagents.length > 0 && (
        <ul className="mt-1 flex flex-col gap-1 pl-2">
          {subagents.map((subagent) => (
            <SubagentLink key={subagent.id} subagent={subagent} onSelectAgent={onSelectAgent} />
          ))}
        </ul>
      )}
    </div>
  )
}

function SubagentLink({
  subagent,
  onSelectAgent,
}: {
  subagent: Agent
  onSelectAgent: (agentId: string) => void
}) {
  return (
    <li>
      <a
        href={`?agent=${encodeURIComponent(subagent.id)}`}
        className="text-xs text-info underline"
        onClick={(event) => {
          event.preventDefault()
          onSelectAgent(subagent.id)
        }}
      >
        {agentLabel(subagent)}
      </a>
    </li>
  )
}

/** `white-space: pre-wrap` plain text, or rendered Markdown with
 * `markdown`, cut past `limits` with a "Show all" button that reveals the
 * rest in place and a "Show less" button that cuts it again (local state,
 * no refetch: the API already returned the full text). */
function Cuttable({
  text,
  mono,
  markdown,
  limits = TOOL_LIMITS,
}: {
  text: string
  mono?: boolean
  markdown?: boolean
  limits?: CutLimits
}) {
  const [expanded, setExpanded] = useState(false)
  const { text: cutText, cut } = cutForDisplay(text, limits)
  const showCut = cut && !expanded
  const shown = showCut ? cutText : text

  return (
    <>
      {markdown ? (
        <MarkdownText text={shown} className="mt-1" />
      ) : (
        <pre className={`mt-1 whitespace-pre-wrap break-words ${mono ? 'font-mono text-xs' : ''}`}>
          {shown}
        </pre>
      )}
      {cut && (
        <button
          type="button"
          className="mt-1 text-xs text-info underline"
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? 'Show less' : 'Show all'}
        </button>
      )}
    </>
  )
}
