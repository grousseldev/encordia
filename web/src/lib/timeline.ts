// Pure helpers for the Timeline (spec #54/#59): none of these touch the
// DOM or fetch anything, so they are exercised directly in Vitest and
// reused by the `Timeline` component.

import type { Agent } from '../bindings/Agent'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import type { Session } from '../bindings/Session'
import type { JsonValue } from '../bindings/serde_json/JsonValue'
import { compareStartedDesc } from './graph'

/** A text longer than this many lines, or than `MAX_TIMELINE_CHARS`
 * characters, is cut for display (`cutForDisplay`). */
export const MAX_TIMELINE_LINES = 20

/** A text longer than this many characters, or than `MAX_TIMELINE_LINES`
 * lines, is cut for display (`cutForDisplay`); covers a single very long
 * line (minified JSON, a base64 blob) that the line limit alone would
 * miss. */
export const MAX_TIMELINE_CHARS = 2000

export interface CutText {
  /** The text to show: `text` itself when not cut, else its prefix. */
  text: string
  /** Whether `text` above is a prefix of the original, so the caller
   * shows a "show all" button. */
  cut: boolean
}

/**
 * Cuts `text` to whichever of `MAX_TIMELINE_LINES` lines or
 * `MAX_TIMELINE_CHARS` characters is reached first: the line cut is
 * applied first, then the character limit is applied on top of what is
 * left, so a text whose first 20 lines already exceed 2 000 characters
 * (or a single very long line) still ends up cut at the character limit.
 */
export function cutForDisplay(text: string): CutText {
  const lines = text.split('\n')
  const cutByLines = lines.length > MAX_TIMELINE_LINES
  const byLines = cutByLines ? lines.slice(0, MAX_TIMELINE_LINES).join('\n') : text
  const cutByChars = byLines.length > MAX_TIMELINE_CHARS
  const result = cutByChars ? byLines.slice(0, MAX_TIMELINE_CHARS) : byLines
  return { text: result, cut: cutByLines || cutByChars }
}

/** A Tool call's `arguments` as 2-space indented JSON, `"null"` when
 * absent (the Source wrote none). */
export function formatArguments(value: JsonValue): string {
  return JSON.stringify(value, null, 2)
}

/**
 * The subagents one Tool call spawned: agents of `session` whose
 * `parent_id` is `agentId` and whose `spawned_by_tool_call` is
 * `toolCallId`, in the same order as the core's `children_of` (most
 * recently started first, ties broken by id ascending), so an oh-my-pi
 * batch `task` call (several subagents from one call) lists them the
 * same way the graph would.
 */
export function spawnedSubagents(session: Session, agentId: string, toolCallId: string): Agent[] {
  return session.agents
    .filter((agent) => agent.parent_id === agentId && agent.spawned_by_tool_call === toolCallId)
    .sort(
      (a, b) =>
        compareStartedDesc(a.started_at, b.started_at) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
    )
}

/**
 * A step's deliverable as the engine reads it (`workflows.rs`): the text of
 * the last Reply of an agent's Timeline that is not blank, untouched.
 * `null` when there is none yet.
 */
export function lastReply(entries: TimelineEntry[]): string | null {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index]
    if (entry.kind === 'reply' && entry.text.trim() !== '') return entry.text
  }
  return null
}
