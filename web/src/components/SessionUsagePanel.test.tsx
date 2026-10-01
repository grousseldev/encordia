import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { SessionDetail } from '../bindings/SessionDetail'
import { sessionKeys } from '../lib/api'
import { sessionDetail } from '../test-data'
import { SessionUsagePanel } from './SessionUsagePanel'

/** A main agent and a subagent that ends after it. */
function twoAgents(): SessionDetail {
  const detail = sessionDetail({ total_cost: { kind: 'estimated', usd: 0.5 } })
  const main = detail.session.agents[0]
  detail.session.agents = [
    { ...main, usage: { input: 1_000, output: 200, cache_read: 3_000, cache_write: 40 }, llm_calls: 3 },
    {
      ...main,
      id: 'sub',
      parent_id: 'main',
      started_at: '2026-01-01T10:01:00Z',
      ended_at: '2026-01-01T10:07:30Z',
      usage: { input: 500, output: 100, cache_read: 1_000, cache_write: 10 },
      llm_calls: 2,
    },
  ]
  return detail
}

function render(detail: SessionDetail | null, sessionId: string | null = 's1', running = false) {
  const client = new QueryClient()
  client.setQueryData(
    sessionKeys.detail('omp', 's1'),
    detail === null ? { found: false } : { found: true, detail },
  )
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <SessionUsagePanel source="omp" sessionId={sessionId} running={running} />
    </QueryClientProvider>,
  )
}

/** The value shown next to `label`. */
function field(markup: string, label: string): string {
  const match = new RegExp(`<dt[^>]*>${label}</dt><dd>([^<]*)</dd>`).exec(markup)
  if (match === null) throw new Error(`no field ${label} in ${markup}`)
  return match[1]
}

describe('SessionUsagePanel', () => {
  it('sums every agent of the session, subagents included', () => {
    const markup = render(twoAgents())

    expect(field(markup, 'Cost')).toBe('~$0.5000')
    expect(field(markup, 'Input tokens')).toBe('1.5k')
    expect(field(markup, 'Output tokens')).toBe('300')
    expect(field(markup, 'Cache read tokens')).toBe('4.0k')
    expect(field(markup, 'Cache write tokens')).toBe('50')
    expect(field(markup, 'LLM calls')).toBe('5')
    expect(field(markup, 'Agents')).toBe('2')
  })

  it('counts the elapsed time from the first start to the last end once the Terminal exited', () => {
    expect(field(render(twoAgents()), 'Elapsed')).toBe('7m30s')
  })

  it('counts the elapsed time up to now while the Terminal runs', () => {
    // The session started in 2026-01-01: far more than an hour ago.
    expect(field(render(twoAgents(), 's1', true), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
  })

  it('is open by default, collapsible', () => {
    expect(render(twoAgents())).toContain('<details open=""')
  })

  it('waits for a session the Terminal has not named or the Archive does not hold yet', () => {
    expect(render(twoAgents(), null)).toContain('Waiting for session')
    expect(render(null)).toContain('Waiting for session')
  })
})
