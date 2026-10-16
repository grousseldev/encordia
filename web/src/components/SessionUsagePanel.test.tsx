import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { SessionDetail } from '../bindings/SessionDetail'
import { sessionKeys } from '../lib/api'
import { fieldValue, twoAgentDetail } from '../test-data'
import { SessionUsagePanel } from './SessionUsagePanel'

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

describe('SessionUsagePanel', () => {
  it('sums every agent of the session, subagents included', () => {
    const markup = render(twoAgentDetail())

    expect(fieldValue(markup, 'Cost')).toBe('~$0.5000')
    expect(fieldValue(markup, 'Input tokens')).toBe('1.5k')
    expect(fieldValue(markup, 'Output tokens')).toBe('300')
    expect(fieldValue(markup, 'Cache read tokens')).toBe('4.0k')
    expect(fieldValue(markup, 'Cache write tokens')).toBe('50')
    expect(fieldValue(markup, 'LLM calls')).toBe('5')
    expect(fieldValue(markup, 'Agents')).toBe('2')
  })

  it('counts the elapsed time from the first start to the last end once the Terminal exited', () => {
    expect(fieldValue(render(twoAgentDetail()), 'Elapsed')).toBe('7m30s')
  })

  it('counts the elapsed time up to now while the Terminal runs', () => {
    // The session started in 2026-01-01: far more than an hour ago.
    expect(fieldValue(render(twoAgentDetail(), 's1', true), 'Elapsed')).toMatch(/^\d+h\d{2}m$/)
  })

  it('shows the main agent\'s Context window gauge under Agents', () => {
    const detail = twoAgentDetail()
    detail.session.agents[0].context = { tokens: 40_000, model: 'demo-model', provider: null }
    detail.agent_context_windows = { main: 200_000 }

    const markup = render(detail)

    const gauge = markup.indexOf('>Context window<')
    expect(gauge).toBeGreaterThan(markup.indexOf('>Agents<'))
    expect(markup.slice(gauge)).toContain('<span class="text-(--success)">20%</span> 40.0k/200.0k')
  })

  it('shows no gauge for a main agent without a Context size', () => {
    expect(render(twoAgentDetail())).not.toContain('Context window')
  })

  it('shows no stale gauge once a refresh of the session fails', () => {
    const detail = twoAgentDetail()
    detail.session.agents[0].context = { tokens: 40_000, model: 'demo-model', provider: null }
    const client = new QueryClient()
    client.setQueryData(sessionKeys.detail('omp', 's1'), { found: true, detail })
    client
      .getQueryCache()
      .find({ queryKey: sessionKeys.detail('omp', 's1') })
      ?.setState({ status: 'error', error: new Error('boom') })

    const markup = renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <SessionUsagePanel source="omp" sessionId="s1" running={false} />
      </QueryClientProvider>,
    )

    expect(markup).toContain('Could not load the session')
    expect(markup).not.toContain('Context window')
  })

  it('is open by default, collapsible', () => {
    expect(render(twoAgentDetail())).toContain('<details open=""')
  })

  it('waits for a session the Terminal has not named or the Archive does not hold yet', () => {
    expect(render(twoAgentDetail(), null)).toContain('Waiting for session')
    expect(render(null)).toContain('Waiting for session')
  })
})
