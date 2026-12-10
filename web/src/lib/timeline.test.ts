import { describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import {
  MAX_TIMELINE_CHARS,
  BUBBLE_LIMITS,
  MAX_TIMELINE_LINES,
  SHORT_LIMITS,
  cutForDisplay,
  formatArguments,
  isSubagent,
  promptLabel,
  replyLabel,
  summarizeArguments,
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
    context: null,
    turn: null,
    calls: [],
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

describe('cutForDisplay thresholds', () => {
  const lines = (n: number) => Array.from({ length: n }, (_, i) => `l${i}`).join('\n')

  it('cuts bubbles past 8 lines', () => {
    expect(cutForDisplay(lines(8), BUBBLE_LIMITS).cut).toBe(false)
    expect(cutForDisplay(lines(9), BUBBLE_LIMITS)).toEqual({ text: lines(8), cut: true })
  })

  it('cuts bubbles past 800 characters', () => {
    expect(cutForDisplay('a'.repeat(800), BUBBLE_LIMITS).cut).toBe(false)
    expect(cutForDisplay('a'.repeat(801), BUBBLE_LIMITS)).toEqual({ text: 'a'.repeat(800), cut: true })
  })

  it('cuts short texts past 3 lines', () => {
    expect(cutForDisplay(lines(3), SHORT_LIMITS).cut).toBe(false)
    expect(cutForDisplay(lines(4), SHORT_LIMITS)).toEqual({ text: lines(3), cut: true })
  })
})

describe('summarizeArguments', () => {
  it('takes the first known key in the fixed order', () => {
    expect(summarizeArguments({ path: 'a.rs', command: 'ls' })?.text).toBe('ls')
    expect(summarizeArguments({ query: 'q', filePath: 'f.rs' })?.text).toBe('f.rs')
    expect(summarizeArguments({ description: 'd', url: 'http://x' })?.text).toBe('http://x')
  })

  it('returns null with no known key or non-object arguments', () => {
    expect(summarizeArguments({ foo: 'bar' })).toBeNull()
    expect(summarizeArguments({ command: 3 })).toBeNull()
    expect(summarizeArguments(null)).toBeNull()
  })

  it('puts the value on one line and truncates with an ellipsis, keeping the full text', () => {
    const result = summarizeArguments({ command: 'echo\n' + 'a'.repeat(20) }, 10)

    expect(result).toEqual({ text: 'echo aaaa…', full: 'echo ' + 'a'.repeat(20) })
  })
})

describe('labels', () => {
  const main = agent({ id: 'main' })
  const sub = agent({ id: 'sub', parent_id: 'main', description: 'Explore auth' })

  it('tells a subagent from the main agent and from an unknown one', () => {
    expect(isSubagent(sub)).toBe(true)
    expect(isSubagent(main)).toBe(false)
    expect(isSubagent(undefined)).toBe(false)
    expect(isSubagent(null)).toBe(false)
  })

  it('labels the main agent', () => {
    expect(promptLabel(main)).toBe('Prompt · user')
    expect(promptLabel(undefined)).toBe('Prompt · user')
    expect(replyLabel(main)).toBe('Reply · main agent')
  })

  it('labels a subagent with its parent and itself', () => {
    expect(promptLabel(sub, agent({ id: 'main', description: 'Lead' }))).toBe('Prompt · from Lead')
    expect(replyLabel(sub)).toBe('Reply · Explore auth')
  })

  it('falls back to the parent id when the parent is not in the session', () => {
    expect(promptLabel(sub, undefined)).toBe('Prompt · from main')
    expect(promptLabel(sub, null)).toBe('Prompt · from main')
  })
})
