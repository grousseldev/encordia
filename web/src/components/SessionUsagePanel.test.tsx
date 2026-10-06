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

  it('is open by default, collapsible', () => {
    expect(render(twoAgentDetail())).toContain('<details open=""')
  })

  it('waits for a session the Terminal has not named or the Archive does not hold yet', () => {
    expect(render(twoAgentDetail(), null)).toContain('Waiting for session')
    expect(render(null)).toContain('Waiting for session')
  })
})
