import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TerminalRow } from '../bindings/TerminalRow'
import { terminalRow } from '../test-data'
import { SessionResume } from './SessionResume'

function render(props: {
  hasProject?: boolean
  source?: string
  terminals?: TerminalRow[]
  error?: string | null
}) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <SessionResume
        hasProject={props.hasProject ?? true}
        source={props.source ?? 'omp'}
        sessionId="s1"
        terminals={props.terminals ?? []}
        error={props.error ?? null}
        pending={false}
        onSubmit={() => {}}
        onReset={() => {}}
      />
    </MemoryRouter>,
  )
}

describe('SessionResume', () => {
  it('offers Resume for a session with a project', () => {
    const markup = render({})

    expect(markup).toContain('Resume')
    expect(markup).not.toContain('Open terminal')
  })

  it('offers nothing for a session without a project', () => {
    const markup = render({ hasProject: false })

    expect(markup).not.toContain('Resume')
    expect(markup).not.toContain('Open terminal')
  })

  it('offers Resume for an OpenCode session', () => {
    const markup = render({ source: 'opencode' })

    expect(markup).toContain('Resume')
    expect(markup).not.toContain('Open terminal')
  })

  it('replaces Resume with a link to the running Terminal of an OpenCode session', () => {
    const markup = render({
      source: 'opencode',
      terminals: [terminalRow({ id: 'oc1', source: 'opencode', current_session: 's1' })],
    })

    expect(markup).toContain('Open terminal')
    expect(markup).toContain('href="/terminals/oc1"')
    expect(markup).not.toContain('Resume')
  })

  it('offers nothing for a Source the web does not know', () => {
    const markup = render({ source: 'not-a-source' })

    expect(markup).not.toContain('Resume')
    expect(markup).not.toContain('Open terminal')
  })

  it('replaces Resume with a link to the running Terminal whose current session it is', () => {
    const markup = render({
      terminals: [terminalRow({ id: 'a b', source: 'omp', current_session: 's1' })],
    })

    expect(markup).toContain('Open terminal')
    expect(markup).toContain('href="/terminals/a%20b"')
    expect(markup).not.toContain('Resume')
  })

  it('keeps Resume for an exited Terminal, another session, another Source or a previous session', () => {
    const markup = render({
      terminals: [
        terminalRow({ current_session: 's1', state: 'exited', exit_code: 0 }),
        terminalRow({ current_session: 's2' }),
        terminalRow({ source: 'claude-code', current_session: 's1' }),
        terminalRow({ current_session: 's2', previous_sessions: ['s1'] }),
      ],
    })

    expect(markup).toContain('Resume')
    expect(markup).not.toContain('Open terminal')
  })
})
