// @vitest-environment jsdom
import { cleanup, fireEvent, render as renderDom, screen } from '@testing-library/react'
import { renderToStaticMarkup } from 'react-dom/server'
import { afterEach, describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import type { TimelineEntry } from '../bindings/TimelineEntry'
import { BUBBLE_LIMITS } from '../lib/timeline'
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

afterEach(cleanup)

describe('Timeline', () => {
  it('shows the empty state when there is no entry', () => {
    const markup = render([])

    expect(markup).toContain('No timeline entry.')
  })

  it('renders a prompt with its label', () => {
    const markup = render([{ kind: 'prompt', timestamp: null, text: 'Fix the flaky test' }])

    expect(markup).toContain('Prompt · user')
    expect(markup).toContain('bg-accent/10')
    expect(markup).toContain('Fix the flaky test')
  })

  it('labels a subagent prompt and reply with its parent and itself', () => {
    const main = agent({ id: 'main', description: 'Lead' })
    const sub = agent({ id: 'sub', parent_id: 'main', description: 'Explore auth' })
    const markup = renderToStaticMarkup(
      <Timeline
        entries={[
          { kind: 'prompt', timestamp: null, text: 'Look' },
          { kind: 'reply', timestamp: null, text: 'Found' },
        ]}
        session={session([main, sub])}
        agentId="sub"
        onSelectAgent={() => {}}
      />,
    )

    expect(markup).toContain('Prompt · from Lead')
    expect(markup).toContain('bg-info/10')
    expect(markup).toContain('Reply · Explore auth')
    expect(markup).toContain('border-info')
  })

  it('shows the key argument summary on the tool call line', () => {
    const markup = render([
      { kind: 'tool_call', timestamp: null, id: 'c', name: 'Bash', arguments: { command: 'ls -la' }, result: { content: 'ok', is_error: false } },
    ])

    expect(markup).toContain('title="ls -la"')
    expect(markup).toContain('>ls -la<')
    expect(markup).toContain('✓')
  })

  it('renders a reply with its label', () => {
    const markup = render([{ kind: 'reply', timestamp: null, text: 'Done.' }])

    expect(markup).toContain('Reply · main agent')
    expect(markup).toContain('Done.')
  })

  it('renders thinking with its label, visible without a click', () => {
    const markup = render([{ kind: 'thinking', timestamp: null, text: 'Let me check the file first.' }])

    expect(markup).toContain('Thinking')
    expect(markup).toContain('Let me check the file first.')
    expect(markup).not.toContain('<details')
  })

  it('renders a compaction summary as a distinct entry with its label', () => {
    const markup = render([
      { kind: 'compaction_summary', timestamp: null, text: 'Kept the last 10 messages.' },
    ])

    expect(markup).toContain('Compaction summary')
    expect(markup).toContain('Kept the last 10 messages.')
    expect(markup).toContain('── Compaction summary')
    expect(markup).toContain('bg-warning/10')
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
    expect(markup).toContain('>Arguments<')
    expect(markup).toContain('>Result<')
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
    expect(markup).toContain('text-error')
    expect(markup).toContain('bg-error/15')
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
    const longText = Array.from({ length: BUBBLE_LIMITS.maxLines + 5 }, (_, i) => `line ${i}`).join('\n')

    const markup = render([{ kind: 'reply', timestamp: null, text: longText }])

    expect(markup).toContain('Show all')
    expect(markup).not.toContain(`line ${BUBBLE_LIMITS.maxLines + 4}`)
    expect(markup).toContain('line 0')
  })

  it.each(['thinking', 'compaction_summary'] as const)(
    'cuts a long %s entry and shows a "show all" button',
    (kind) => {
      const text = Array.from({ length: 5 }, (_, i) => `line ${i}`).join('\n')

      const markup = render([{ kind, timestamp: null, text }])

      expect(markup).toContain('Show all')
      expect(markup).toContain('line 0')
      expect(markup).not.toContain('line 3')
    },
  )

  it('reveals the rest of a cut text with "Show all" and cuts it again with "Show less"', () => {
    const count = BUBBLE_LIMITS.maxLines + 5
    const lastLine = `line ${count - 1}`
    const longText = Array.from({ length: count }, (_, i) => `line ${i}`).join('\n')
    renderDom(
      <Timeline
        entries={[{ kind: 'reply', timestamp: null, text: longText }]}
        session={session([agent({ id: 'main' })])}
        agentId="main"
        onSelectAgent={() => {}}
      />,
    )
    expect(document.body.textContent).not.toContain(lastLine)

    fireEvent.click(screen.getByRole('button', { name: 'Show all' }))

    expect(document.body.textContent).toContain(lastLine)
    expect(screen.queryByRole('button', { name: 'Show all' })).toBeNull()

    fireEvent.click(screen.getByRole('button', { name: 'Show less' }))

    expect(document.body.textContent).not.toContain(lastLine)
    expect(screen.getByRole('button', { name: 'Show all' })).toBeTruthy()
  })
})
