import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { TerminalRow } from '../bindings/TerminalRow'
import { sessionKeys } from '../lib/api'
import { sessionDetail, terminalRow } from '../test-data'
import { SessionGraphView } from './SessionGraphView'
import { TerminalGraphPane } from './TerminalGraphPane'

/** A query client already holding the given session detail answers
 * (`{ found: false }` = the API's 404), so a server render sees them. */
function clientWith(
  details: Record<string, SessionDetail | null>,
  source = 'omp',
): QueryClient {
  const client = new QueryClient()
  for (const [sessionId, detail] of Object.entries(details)) {
    client.setQueryData(
      sessionKeys.detail(source, sessionId),
      detail === null ? { found: false } : { found: true, detail },
    )
  }
  return client
}

function render(client: QueryClient, terminal: Partial<TerminalRow>) {
  const row = terminalRow(terminal)
  return renderToStaticMarkup(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <TerminalGraphPane
          source={row.source}
          currentSession={row.current_session}
          previousSessions={row.previous_sessions}
        />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

describe('TerminalGraphPane', () => {
  it('waits for a session while the Terminal has none', () => {
    const markup = render(clientWith({}), { current_session: null })

    expect(markup).toContain('Waiting for session')
  })

  it('waits for a session while the current session is not archived yet (detail not found)', () => {
    const markup = render(clientWith({ s1: null }), { current_session: 's1' })

    expect(markup).toContain('Waiting for session')
  })

  it('shows the graph, not the waiting message, once the session detail is there', () => {
    const markup = render(clientWith({ s1: sessionDetail() }), { current_session: 's1' })

    expect(markup).not.toContain('Waiting for session')
  })

  it('lists the previous sessions as links to their session pages, most recent first', () => {
    const markup = render(clientWith({}), {
      current_session: null,
      previous_sessions: ['newer', 'older'],
    })

    expect(markup).toContain('href="/sessions/omp/newer"')
    expect(markup).toContain('href="/sessions/omp/older"')
    expect(markup.indexOf('/sessions/omp/newer')).toBeLessThan(markup.indexOf('/sessions/omp/older'))
  })

  it('has no strip while the Terminal has no previous session', () => {
    const markup = render(clientWith({}), { previous_sessions: [] })

    expect(markup).not.toContain('Previous sessions')
  })
})

describe('SessionGraphView', () => {
  function renderView(detailOpen: boolean) {
    return renderToStaticMarkup(
      <QueryClientProvider client={clientWith({ s1: sessionDetail() })}>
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
