import { describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import {
  MAX_TIMELINE_CHARS,
  MAX_TIMELINE_LINES,
  cutForDisplay,
  formatArguments,
  lastReply,
  spawnedSubagents,
} from './timeline'

function agent(overrides: Partial<Agent> & Pick<Agent, 'id'>): Agent {
  return {
    parent_id: null,
    spawned_by_tool_call: null,
    agent_type: null,
    description: null,
    model: null,
    provider: null,
    started_at: null,
    ended_at: null,
    llm_calls: 0,
    usage: { input: 0, output: 0, cache_read: 0, cache_write: 0 },
    recorded_cost: null,
    tool_calls: [],
    timeline: [],
    ...overrides,
  }
}

function session(agents: Agent[]): Session {
  return { id: 's1', source: 'oh-my-pi', cwd: '/repo', agents, issues: [] }
}

describe('cutForDisplay', () => {
  it('keeps a text at exactly the line limit uncut', () => {
    const text = Array.from({ length: MAX_TIMELINE_LINES }, (_, i) => `line ${i}`).join('\n')

    expect(cutForDisplay(text)).toEqual({ text, cut: false })
  })

  it('cuts a text one line over the line limit to the first 20 lines', () => {
    const lines = Array.from({ length: MAX_TIMELINE_LINES + 1 }, (_, i) => `line ${i}`)
    const text = lines.join('\n')

    expect(cutForDisplay(text)).toEqual({ text: lines.slice(0, MAX_TIMELINE_LINES).join('\n'), cut: true })
  })

  it('keeps a text at exactly the character limit uncut', () => {
    const text = 'a'.repeat(MAX_TIMELINE_CHARS)

    expect(cutForDisplay(text)).toEqual({ text, cut: false })
  })

  it('cuts a text one character over the character limit to the first 2 000 characters', () => {
    const text = 'a'.repeat(MAX_TIMELINE_CHARS + 1)

    expect(cutForDisplay(text)).toEqual({ text: 'a'.repeat(MAX_TIMELINE_CHARS), cut: true })
  })

  it('cuts a single very long line by the character limit, the line limit never applying', () => {
    const text = 'a'.repeat(MAX_TIMELINE_CHARS * 2)

    expect(cutForDisplay(text)).toEqual({ text: 'a'.repeat(MAX_TIMELINE_CHARS), cut: true })
  })

  it('applies the character limit on top of the line cut when 20 short lines already overflow it', () => {
    const lines = Array.from({ length: MAX_TIMELINE_LINES + 5 }, () => 'x'.repeat(150))
    const text = lines.join('\n')

    const result = cutForDisplay(text)

    expect(result.cut).toBe(true)
    expect(result.text).toBe(text.slice(0, MAX_TIMELINE_CHARS))
  })
})

describe('formatArguments', () => {
  it('indents an object with 2 spaces', () => {
    expect(formatArguments({ path: 'src/main.rs', limit: 10 })).toBe(
      '{\n  "path": "src/main.rs",\n  "limit": 10\n}',
    )
  })

  it('indents a nested value', () => {
    expect(formatArguments({ a: { b: [1, 2] } })).toBe('{\n  "a": {\n    "b": [\n      1,\n      2\n    ]\n  }\n}')
  })

  it('renders a null value (arguments absent) as the literal null', () => {
    expect(formatArguments(null)).toBe('null')
  })
})

describe('spawnedSubagents', () => {
  it('returns no agent when the tool call spawned none', () => {
    const main = agent({ id: 'main' })

    expect(spawnedSubagents(session([main]), 'main', 'call-1')).toEqual([])
  })

  it('returns the one subagent a tool call spawned', () => {
    const main = agent({ id: 'main' })
    const sub = agent({ id: 'sub', parent_id: 'main', spawned_by_tool_call: 'call-1' })

    expect(spawnedSubagents(session([main, sub]), 'main', 'call-1')).toEqual([sub])
  })

  it('orders several subagents of one batch call most-recently-started first, ties by id', () => {
    const main = agent({ id: 'main' })
    const early = agent({
      id: 'b',
      parent_id: 'main',
      spawned_by_tool_call: 'call-1',
      started_at: '2024-01-01T00:00:00Z',
    })
    const late = agent({
      id: 'a',
      parent_id: 'main',
      spawned_by_tool_call: 'call-1',
      started_at: '2024-01-01T00:01:00Z',
    })
    const noStart = agent({ id: 'c', parent_id: 'main', spawned_by_tool_call: 'call-1' })

    expect(spawnedSubagents(session([main, early, late, noStart]), 'main', 'call-1')).toEqual([
      late,
      early,
      noStart,
    ])
  })

  it('ignores a call id that spawned no agent in this session', () => {
    const main = agent({ id: 'main' })
    const sub = agent({ id: 'sub', parent_id: 'main', spawned_by_tool_call: 'call-1' })

    expect(spawnedSubagents(session([main, sub]), 'main', 'call-does-not-exist')).toEqual([])
  })

  it('ignores a subagent spawned by the same tool call id under a different parent', () => {
    const main = agent({ id: 'main' })
    const otherParent = agent({ id: 'other' })
    const sub = agent({ id: 'sub', parent_id: 'other', spawned_by_tool_call: 'call-1' })

    expect(spawnedSubagents(session([main, otherParent, sub]), 'main', 'call-1')).toEqual([])
  })
})

describe('lastReply', () => {
  const reply = (text: string): TimelineEntry => ({ kind: 'reply', timestamp: null, text })
  const prompt = (text: string): TimelineEntry => ({ kind: 'prompt', timestamp: null, text })

  it('is the text of the last Reply, whatever follows it', () => {
    const entries: TimelineEntry[] = [
      prompt('go'),
      reply('first'),
      reply('the plan'),
      { kind: 'thinking', timestamp: null, text: 'hmm' },
      prompt('thanks'),
    ]

    expect(lastReply(entries)).toBe('the plan')
  })

  it('skips empty and blank trailing Replies, as the engine does', () => {
    expect(lastReply([reply('the plan'), reply(''), reply('  \n ')])).toBe('the plan')
  })

  it('keeps the text of the Reply untouched', () => {
    expect(lastReply([reply('  indented\n\nbody\n')])).toBe('  indented\n\nbody\n')
  })

  it('is null without any Reply, or with only blank ones', () => {
    expect(lastReply([])).toBeNull()
    expect(lastReply([prompt('go'), reply('')])).toBeNull()
  })
})
