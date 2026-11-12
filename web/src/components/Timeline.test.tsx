import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import { MAX_TIMELINE_LINES } from '../lib/timeline'
import { Timeline } from './Timeline'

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

function render(entries: TimelineEntry[], sessionAgents: Agent[] = [agent({ id: 'main' })]) {
  return renderToStaticMarkup(
    <Timeline entries={entries} session={session(sessionAgents)} agentId="main" onSelectAgent={() => {}} />,
  )
}

describe('Timeline', () => {
  it('shows the empty state when there is no entry', () => {
    const markup = render([])

    expect(markup).toContain('No timeline entry.')
  })

  it('renders a prompt with its label', () => {
    const markup = render([{ kind: 'prompt', timestamp: null, text: 'Fix the flaky test' }])

    expect(markup).toContain('Prompt')
    expect(markup).toContain('Fix the flaky test')
  })

  it('renders a reply with its label', () => {
    const markup = render([{ kind: 'reply', timestamp: null, text: 'Done.' }])

    expect(markup).toContain('Reply')
    expect(markup).toContain('Done.')
  })

  it('renders thinking with its label, closed by default', () => {
    const markup = render([{ kind: 'thinking', timestamp: null, text: 'Let me check the file first.' }])

    expect(markup).toContain('Thinking')
    expect(markup).toContain('Let me check the file first.')
    expect(markup).toContain('<details')
    expect(markup).not.toContain(' open=""')
  })

  it('renders a compaction summary as a distinct entry with its label', () => {
    const markup = render([
      { kind: 'compaction_summary', timestamp: null, text: 'Kept the last 10 messages.' },
    ])

    expect(markup).toContain('Compaction summary')
    expect(markup).toContain('Kept the last 10 messages.')
    expect(markup).toContain('border-amber-300')
  })

  it('renders a tool call with its name, arguments and result in a closed details element', () => {
    const markup = render([
      {
        kind: 'tool_call',
        timestamp: '2024-01-01T00:00:00Z',
        id: 'call-1',
        name: 'Read',
        arguments: { path: 'src/main.rs' },
        result: { content: 'fn main() {}', is_error: false },
      },
    ])

    expect(markup).toContain('Read')
    expect(markup).toContain('&quot;path&quot;: &quot;src/main.rs&quot;')
    expect(markup).toContain('fn main() {}')
    expect(markup).not.toContain(' open=""')
    expect(markup).not.toContain('error')
    expect(markup).not.toContain('no result')
  })

  it('renders null arguments as the literal null', () => {
    const markup = render([
      {
        kind: 'tool_call',
        timestamp: null,
        id: 'call-1',
        name: 'ListDir',
        arguments: null,
        result: null,
      },
    ])

    expect(markup).toContain('>null<')
  })

  it('flags a failed tool call with a red error badge and shows its error text', () => {
    const markup = render([
      {
        kind: 'tool_call',
        timestamp: null,
        id: 'call-1',
        name: 'Bash',
        arguments: { command: 'exit 1' },
        result: { content: 'command failed', is_error: true },
      },
    ])

    expect(markup).toContain('error')
    expect(markup).toContain('command failed')
    expect(markup).toContain('text-red-700')
    expect(markup).toContain('text-red-800')
  })

  it('shows a "no result" note for a tool call with no result', () => {
    const markup = render([
      {
        kind: 'tool_call',
        timestamp: null,
        id: 'call-1',
        name: 'Bash',
        arguments: {},
        result: null,
      },
    ])

    expect(markup).toContain('no result')
  })

  it('passes a non-text result placeholder through as-is', () => {
    const markup = render([
      {
        kind: 'tool_call',
        timestamp: null,
        id: 'call-1',
        name: 'Read',
        arguments: { path: 'diagram.png' },
        result: { content: '[image]', is_error: false },
      },
    ])

    expect(markup).toContain('[image]')
  })

  it('links to each subagent one tool call spawned, labelled like the graph node, targeting ?agent=', () => {
    const main = agent({ id: 'main' })
    const first = agent({
      id: 'sub-1',
      parent_id: 'main',
      spawned_by_tool_call: 'call-1',
      description: 'Explore the auth module',
      started_at: '2024-01-01T00:00:00Z',
    })
    const second = agent({
      id: 'sub-2',
      parent_id: 'main',
      spawned_by_tool_call: 'call-1',
      agent_type: 'Explore',
      started_at: '2024-01-01T00:01:00Z',
    })

    const markup = render(
      [
        {
          kind: 'tool_call',
          timestamp: null,
          id: 'call-1',
          name: 'task',
          arguments: {},
          result: null,
        },
      ],
      [main, first, second],
    )

    expect(markup).toContain('href="?agent=sub-1"')
    expect(markup).toContain('Explore the auth module')
    expect(markup).toContain('href="?agent=sub-2"')
    expect(markup).toContain('>Explore<')
  })

  it('cuts a long text and shows a "show all" button', () => {
    const longText = Array.from({ length: MAX_TIMELINE_LINES + 5 }, (_, i) => `line ${i}`).join('\n')

    const markup = render([{ kind: 'reply', timestamp: null, text: longText }])

    expect(markup).toContain('Show all')
    expect(markup).not.toContain(`line ${MAX_TIMELINE_LINES + 4}`)
    expect(markup).toContain('line 0')
  })
})
