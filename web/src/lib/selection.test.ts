import { describe, expect, it } from 'vitest'
import type { Agent } from '../bindings/Agent'
import type { Session } from '../bindings/Session'
import { findSelectedAgent } from './selection'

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

describe('findSelectedAgent', () => {
  it('resolves a known id to its agent', () => {
    const main = agent({ id: 'a1' })
    const sub = agent({ id: 'a2', parent_id: 'a1' })

    expect(findSelectedAgent(session([main, sub]), 'a2')).toBe(sub)
  })

  it('resolves an unknown id to none', () => {
    const main = agent({ id: 'a1' })

    expect(findSelectedAgent(session([main]), 'does-not-exist')).toBeNull()
  })

  it('resolves no id to none', () => {
    const main = agent({ id: 'a1' })

    expect(findSelectedAgent(session([main]), null)).toBeNull()
  })
})
