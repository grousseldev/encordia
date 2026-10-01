import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { sessionKeys } from '../lib/api'
import { sessionDetail } from '../test-data'
import { SessionGraphView } from './SessionGraphView'

describe('SessionGraphView', () => {
  function renderView(detailOpen: boolean) {
    const client = new QueryClient()
    client.setQueryData(sessionKeys.detail('omp', 's1'), { found: true, detail: sessionDetail() })
    return renderToStaticMarkup(
      <QueryClientProvider client={client}>
        <SessionGraphView
          source="omp"
          sessionId="s1"
          selectedAgentId={null}
          onSelectAgent={() => {}}
          detailOpen={detailOpen}
        />
      </QueryClientProvider>,
    )
  }

  it('keeps the detail panel collapsed when asked to', () => {
    expect(renderView(false)).not.toContain('Working directory')
  })

  it('shows the detail panel (session summary) when open', () => {
    expect(renderView(true)).toContain('Working directory')
  })
})
