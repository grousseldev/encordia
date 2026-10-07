import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { sessionDetail } from '../test-data'
import { sessionKeys, type SessionDetailResult } from './api'
import { useDeliverablePreview } from './useDeliverablePreview'

/** The preview the hook gives for `sessionId`, the session detail cache
 * holding `cached` (nothing cached: the query is still loading). */
function preview(sessionId: string | null, cached?: SessionDetailResult): string {
  const client = new QueryClient()
  if (cached !== undefined) client.setQueryData(sessionKeys.detail('omp', 's1'), cached)
  function Probe() {
    return <>{JSON.stringify(useDeliverablePreview('omp', sessionId))}</>
  }
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <Probe />
    </QueryClientProvider>,
  ).replaceAll('&quot;', '"')
}

describe('useDeliverablePreview', () => {
  it("is the session detail's deliverable, untouched", () => {
    const detail = sessionDetail({ deliverable: '  ## Plan\n\n- one\n' })

    expect(preview('s1', { found: true, detail })).toBe(
      '{"status":"ready","deliverable":"  ## Plan\\n\\n- one\\n"}',
    )
  })

  it('is empty when the session detail has none', () => {
    expect(preview('s1', { found: true, detail: sessionDetail({ deliverable: null }) })).toBe(
      '{"status":"ready","deliverable":null}',
    )
  })

  it('is empty when the Archive does not hold the session yet, or the Source has not named it', () => {
    expect(preview('s1', { found: false })).toBe('{"status":"ready","deliverable":null}')
    expect(preview(null)).toBe('{"status":"ready","deliverable":null}')
  })

  it('is loading until the session detail is known', () => {
    expect(preview('s1')).toBe('{"status":"loading","deliverable":null}')
  })
})
