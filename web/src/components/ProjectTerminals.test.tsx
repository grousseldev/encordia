import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { TerminalRow } from '../bindings/TerminalRow'
import { terminalRow } from '../test-data'
import { ProjectTerminals } from './ProjectTerminals'

function render(terminals: TerminalRow[]) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectTerminals terminals={terminals} onClose={() => {}} closing={false} />
    </MemoryRouter>,
  )
}

describe('ProjectTerminals', () => {
  it('lists a running Terminal: Source, directory, current session, state, Open and Close', () => {
    const markup = render([
      terminalRow({
        id: 't9',
        source: 'claude-code',
        cwd: '/Users/demo/code/my-app-feat-x',
        current_session: 'sess-1',
      }),
    ])

    expect(markup).toContain('Claude Code')
    expect(markup).toContain('/Users/demo/code/my-app-feat-x')
    expect(markup).toContain('href="/sessions/claude-code/sess-1"')
    expect(markup).toContain('running')
    expect(markup).toContain('href="/terminals/t9"')
    expect(markup).toContain('>Open<')
    expect(markup).toContain('>Close<')
  })

  it('shows the exit code of an exited Terminal', () => {
    const markup = render([terminalRow({ state: 'exited', exit_code: 3 })])

    expect(markup).toContain('exited (code 3)')
    expect(markup).not.toContain('>running<')
  })

  it('names oh-my-pi and waits for a session that is not known yet', () => {
    const markup = render([terminalRow({ source: 'omp', current_session: null })])

    expect(markup).toContain('oh-my-pi')
    expect(markup).not.toContain('href="/sessions/')
    expect(markup).toContain('waiting for session')
  })

  it('says so when the project has no Terminal', () => {
    const markup = render([])

    expect(markup).toContain('No terminal')
    expect(markup).not.toContain('<table')
  })
})

describe('ProjectTerminals, a step Terminal', () => {
  it("links to the step's Workflow, and only for a Terminal that runs a step", () => {
    const markup = render([
      terminalRow({
        id: 't1',
        workflow: { id: 7, name: 'Release run', step_id: 'implement', item_id: null },
      }),
      terminalRow({ id: 't2', workflow: null }),
    ])

    expect(markup).toContain('Workflow Release run · step implement')
    expect(markup).toContain('href="/workflows/7"')
    expect(markup.match(/href="\/workflows\//g)).toHaveLength(1)
  })

  it('names the item of a Terminal that runs one', () => {
    const markup = render([
      terminalRow({
        id: 't1',
        workflow: { id: 7, name: 'Release run', step_id: 'implement', item_id: 't42' },
      }),
    ])

    expect(markup).toContain('Workflow Release run · step implement · item t42')
  })
})
