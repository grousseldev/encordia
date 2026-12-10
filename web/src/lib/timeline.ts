// Pure helpers for the Timeline (spec #54/#59): none of these touch the
// DOM or fetch anything, so they are exercised directly in Vitest and
// reused by the `Timeline` component.

import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { JsonValue } from '../bindings/serde_json/JsonValue'
import { agentLabel } from './format'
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

export interface CutLimits {
  maxLines: number
  maxChars: number
}

/** Tool arguments and results, as before the chat view. */
export const TOOL_LIMITS: CutLimits = { maxLines: MAX_TIMELINE_LINES, maxChars: MAX_TIMELINE_CHARS }

/** Prompt and Reply bubbles. */
export const BUBBLE_LIMITS: CutLimits = { maxLines: 8, maxChars: 800 }

/** Thinking and compaction summary. */
export const SHORT_LIMITS: CutLimits = { maxLines: 3, maxChars: 800 }

/**
 * Cuts `text` to whichever of `maxLines` lines or `maxChars` characters
 * is reached first: the line cut is applied first, then the character
 * limit on top of what is left, so a single very long line is still cut.
 */
export function cutForDisplay(text: string, limits: CutLimits = TOOL_LIMITS): CutText {
  const lines = text.split('\n')
  const cutByLines = lines.length > limits.maxLines
  const byLines = cutByLines ? lines.slice(0, limits.maxLines).join('\n') : text
  const cutByChars = byLines.length > limits.maxChars
  const result = cutByChars ? byLines.slice(0, limits.maxChars) : byLines
  return { text: result, cut: cutByLines || cutByChars }
}

const KEY_ARGUMENT_NAMES = [
  'command',
  'file_path',
  'filePath',
  'path',
  'pattern',
  'url',
  'query',
  'description',
]

/** Maximum length of a Tool call's key argument summary. */
export const MAX_SUMMARY_CHARS = 80

/**
 * One line describing a Tool call's arguments: the value of the first
 * key present among `KEY_ARGUMENT_NAMES`, on one line, cut with `…` past
 * `maxChars`. `full` is the untruncated one-line text (for a `title`).
 * `null` when no known key holds a string.
 */
export function summarizeArguments(
  value: JsonValue,
  maxChars: number = MAX_SUMMARY_CHARS,
): { text: string; full: string } | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null
  for (const key of KEY_ARGUMENT_NAMES) {
    const found = value[key]
    if (typeof found === 'string') {
      const full = found.replace(/\s+/g, ' ').trim()
      const text = full.length > maxChars ? `${full.slice(0, maxChars - 1)}…` : full
      return { text, full }
    }
  }
  return null
}

/** Whether `agent` is a subagent (it has a parent); `false` for the main
 * agent and for an unknown one. */
export function isSubagent<T extends Pick<Agent, 'parent_id'>>(
  agent: T | undefined | null,
): agent is T & { parent_id: string } {
  return agent !== undefined && agent !== null && agent.parent_id !== null
}

/** Label of a Prompt bubble: `Prompt · user` for the main agent (or an
 * unknown one), `Prompt · from <parent>` for a subagent. A `parent` missing
 * from the session falls back to the parent id. */
export function promptLabel(
  agent: Pick<Agent, 'parent_id'> | undefined | null,
  parent?: Pick<Agent, 'id' | 'description' | 'agent_type'> | null,
): string {
  if (!isSubagent(agent)) return 'Prompt · user'
  return `Prompt · from ${agentLabel(parent ?? { id: agent.parent_id, description: null, agent_type: null })}`
}

/** Label of a Reply bubble: `Reply · main agent` or `Reply · <agent>`. */
export function replyLabel(
  agent: Pick<Agent, 'id' | 'description' | 'agent_type' | 'parent_id'>,
): string {
  return isSubagent(agent) ? `Reply · ${agentLabel(agent)}` : 'Reply · main agent'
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
