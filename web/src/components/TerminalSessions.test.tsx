import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TerminalRow } from '../bindings/TerminalRow'
import { terminalRow } from '../test-data'
import { TerminalSessions } from './TerminalSessions'

function render(terminal: Partial<TerminalRow>) {
  const row = terminalRow(terminal)
  return renderToStaticMarkup(
    <MemoryRouter>
      <TerminalSessions
        source={row.source}
        currentSession={row.current_session}
        previousSessions={row.previous_sessions}
      />
    </MemoryRouter>,
  )
}

describe('TerminalSessions', () => {
  it('shows nothing while the Terminal has no session yet and none before', () => {
    expect(render({ current_session: null, previous_sessions: [] })).toBe('')
  })

  it("links the current session's page, where its Agent graph is", () => {
    const markup = render({ current_session: 's1' })

    expect(markup).toContain('href="/sessions/omp/s1"')
    expect(markup).toContain('Open session')
  })

  it('lists the previous sessions as links to their session pages, most recent first', () => {
    const markup = render({ current_session: null, previous_sessions: ['newer', 'older'] })

    expect(markup).toContain('href="/sessions/omp/newer"')
    expect(markup).toContain('href="/sessions/omp/older"')
    expect(markup.indexOf('/sessions/omp/newer')).toBeLessThan(markup.indexOf('/sessions/omp/older'))
  })

  it('has no previous sessions line while the Terminal has none', () => {
    expect(render({ previous_sessions: [] })).not.toContain('Previous sessions')
  })
})
