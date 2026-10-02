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
import { cutForDisplay, formatArguments, spawnedSubagents } from '../lib/timeline'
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
    return <p className="mt-2 text-neutral-500">No timeline entry.</p>
  }

  return (
    <ul className="mt-2 flex flex-col gap-2">
      {entries.map((entry, index) => (
        // Entries have no stable id of their own (only a Tool call
        // carries one): the list itself never reorders or is filtered,
        // so the index is a safe key.
        <li key={index}>
          <TimelineEntryView entry={entry} session={session} agentId={agentId} onSelectAgent={onSelectAgent} />
        </li>
      ))}
    </ul>
  )
}

function TimelineEntryView({
  entry,
  session,
  agentId,
  onSelectAgent,
}: {
  entry: TimelineEntry
  session: Session
  agentId: string
  onSelectAgent: (agentId: string) => void
}) {
  switch (entry.kind) {
    case 'prompt':
      return <TextEntry label="Prompt" timestamp={entry.timestamp} text={entry.text} />
    case 'reply':
      return <TextEntry label="Reply" timestamp={entry.timestamp} text={entry.text} />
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

function EntryHeader({ label, timestamp }: { label: string; timestamp: string | null }) {
  return (
    <div className="flex items-baseline justify-between gap-2 text-xs">
      <span className="font-medium text-neutral-700">{label}</span>
      <span className="shrink-0 text-neutral-500">{formatTimestamp(timestamp)}</span>
    </div>
  )
}

function TextEntry({
  label,
  timestamp,
  text,
}: {
  label: string
  timestamp: string | null
  text: string
}) {
  return (
    <div className="border-b border-neutral-100 py-2">
      <EntryHeader label={label} timestamp={timestamp} />
      <Cuttable text={text} markdown />
    </div>
  )
}

function ThinkingEntry({ timestamp, text }: { timestamp: string | null; text: string }) {
  return (
    <details className="border-b border-neutral-100 py-2">
      <summary className="flex cursor-pointer items-baseline justify-between gap-2 text-xs">
        <span className="font-medium text-neutral-700">Thinking</span>
        <span className="shrink-0 text-neutral-500">{formatTimestamp(timestamp)}</span>
      </summary>
      <div className="mt-1">
        <Cuttable text={text} />
      </div>
    </details>
  )
}

function CompactionEntry({ timestamp, text }: { timestamp: string | null; text: string }) {
  return (
    <div className="rounded border border-amber-300 bg-amber-50 p-2">
      <EntryHeader label="Compaction summary" timestamp={timestamp} />
      <Cuttable text={text} />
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

  return (
    <div className="border-b border-neutral-100 py-2">
      <details>
        <summary className="flex cursor-pointer items-baseline justify-between gap-2 text-xs">
          <span className="truncate font-medium text-neutral-700" title={entry.name}>
            {entry.name}
          </span>
          <span className="flex shrink-0 items-center gap-2">
            {entry.result?.is_error && (
              <span className="rounded bg-red-100 px-1.5 py-0.5 text-red-800">error</span>
            )}
            {entry.result === null && (
              <span className="rounded bg-neutral-100 px-1.5 py-0.5 text-neutral-600">no result</span>
            )}
            <span className="text-neutral-500">{formatTimestamp(entry.timestamp)}</span>
          </span>
        </summary>
        <div className="mt-1 flex flex-col gap-2">
          <div>
            <div className="text-xs font-medium text-neutral-500">Arguments</div>
            <Cuttable text={formatArguments(entry.arguments)} mono />
          </div>
          {entry.result && (
            <div>
              <div className="text-xs font-medium text-neutral-500">Result</div>
              <div className={entry.result.is_error ? 'text-red-700' : undefined}>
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
        className="text-xs text-blue-600 underline"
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
 * `markdown` (a Prompt or a Reply), cut past `cutForDisplay`'s limits
 * with a "show all" button that reveals the rest in place (local state,
 * no refetch: the API already returned the full text). */
function Cuttable({ text, mono, markdown }: { text: string; mono?: boolean; markdown?: boolean }) {
  const [expanded, setExpanded] = useState(false)
  const { text: cutText, cut } = cutForDisplay(text)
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
      {showCut && (
        <button
          type="button"
          className="mt-1 text-xs text-blue-600 underline"
          onClick={() => setExpanded(true)}
        >
          Show all
        </button>
      )}
    </>
  )
}
