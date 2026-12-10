// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import { BUBBLE_LIMITS } from '../lib/timeline'
import { Timeline } from './Timeline'

const main: Agent = {
  id: 'main',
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
}

const session: Session = { id: 's1', source: 'oh-my-pi', cwd: '/repo', agents: [main], issues: [] }

afterEach(cleanup)

describe('Timeline', () => {
  it('reveals the rest of a cut text with "Show all" and cuts it again with "Show less"', () => {
    const count = BUBBLE_LIMITS.maxLines + 5
    const lastLine = `line ${count - 1}`
    const longText = Array.from({ length: count }, (_, i) => `line ${i}`).join('\n')
    render(
      <Timeline
        entries={[{ kind: 'reply', timestamp: null, text: longText }]}
        session={session}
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
