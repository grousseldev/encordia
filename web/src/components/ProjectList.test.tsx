import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectRow } from '../bindings/ProjectRow'
import { projectRow } from '../test-data'
import { ProjectList } from './ProjectList'

function render(projects: ProjectRow[], showHidden = false) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectList projects={projects} showHidden={showHidden} />
    </MemoryRouter>,
  )
}

describe('ProjectList', () => {
  it("shows a project's name from its root, its root, session count and cost, linked to its page", () => {
    const markup = render([
      projectRow({ id: 12, root: '/Users/demo/code/my-app', session_count: 7 }),
    ])

    expect(markup).toContain('my-app')
    expect(markup).toContain('/Users/demo/code/my-app')
    expect(markup).toContain('>7<')
    expect(markup).toContain('$1.5000')
    expect(markup).toContain('href="/projects/12"')
  })

  it('marks a cost with an estimated part ~$ and an unknown cost as unknown, never $0', () => {
    const markup = render([
      projectRow({ id: 1, cost: { kind: 'estimated', usd: 2.25, unknown_calls: 0 } }),
      projectRow({
        id: 2,
        root: '/Users/demo/code/other',
        cost: { kind: 'unknown', usd: null, unknown_calls: 0 },
      }),
    ])

    expect(markup).toContain('~$2.2500')
    expect(markup).toContain('$?')
    expect(markup).not.toContain('$0')
  })

  it('lists the virtual "No project" under its own name, linked to /projects/none', () => {
    const markup = render([projectRow({ id: null, root: null, session_count: 2 })])

    expect(markup).toContain('No project')
    expect(markup).toContain('href="/projects/none"')
  })

  it('shows a project with no session and no activity yet', () => {
    const markup = render([
      projectRow({ id: 5, root: '/Users/demo/code/fresh', session_count: 0, last_activity: null }),
    ])

    expect(markup).toContain('fresh')
    expect(markup).toContain('>0<')
    expect(markup).toContain('>?<')
  })

  it('leaves hidden projects out by default', () => {
    const markup = render([
      projectRow({ id: 1, root: '/Users/demo/code/visible' }),
      projectRow({ id: 2, root: '/Users/demo/code/stale', hidden: true }),
    ])

    expect(markup).toContain('visible')
    expect(markup).not.toContain('stale')
  })

  it('shows hidden projects marked hidden when asked to', () => {
    const markup = render(
      [
        projectRow({ id: 1, root: '/Users/demo/code/visible' }),
        projectRow({ id: 2, root: '/Users/demo/code/stale', hidden: true }),
      ],
      true,
    )

    expect(markup).toContain('stale')
    expect(markup.match(/>hidden</g)).toHaveLength(1)
  })

  it('explains how projects appear when there is none', () => {
    const markup = render([])

    expect(markup).toContain('No project yet')
    expect(markup).toContain('Add project')
    expect(markup).not.toContain('<table')
  })

  it('tells apart "everything is hidden" from "nothing yet"', () => {
    const markup = render([projectRow({ hidden: true })])

    expect(markup).toContain('Every project is hidden')
    expect(markup).not.toContain('No project yet')
  })
})
