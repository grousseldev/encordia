import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { ProjectActivity } from '../bindings/ProjectActivity'
import { HomeTopProjects } from './HomeTopProjects'

function row(overrides: Partial<ProjectActivity> = {}): ProjectActivity {
  return {
    project: { id: 12, name: 'my-app' },
    cost: { kind: 'recorded', usd: 7.5, unknown_calls: 0 },
    share: 0.6,
    sessions: 4,
    last_activity: '2026-10-30T09:15:00Z',
    ...overrides,
  }
}

function render(projects: ProjectActivity[]) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <HomeTopProjects projects={projects} />
    </MemoryRouter>,
  )
}

/** The text of the row that holds `label`. */
function rowText(markup: string, label: string): string {
  const item = markup.match(new RegExp(`<li[^>]*>(?:(?!</li>).)*${label}.*?</li>`))
  expect(item, `no row for ${label}`).not.toBeNull()
  return (item?.[0] ?? '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ')
}

describe('HomeTopProjects', () => {
  it('titles the block and shows a project with its cost, Share, sessions and last activity', () => {
    const markup = render([row()])

    expect(markup).toMatch(/<h2[^>]*>Top projects by cost<\/h2>/)
    const text = rowText(markup, 'my-app')
    expect(text).toContain('$7.5000')
    expect(text).toContain('60.0%')
    expect(text).toContain('4 sessions')
    expect(text).toContain(new Date('2026-10-30T09:15:00Z').toLocaleString())
  })

  it('links each project to its Stats tab', () => {
    const markup = render([row(), row({ project: { id: 7, name: 'other' } })])

    expect(markup).toMatch(/<a [^>]*href="\/projects\/12\?tab=stats"[^>]*>my-app<\/a>/)
    expect(markup).toMatch(/<a [^>]*href="\/projects\/7\?tab=stats"[^>]*>other<\/a>/)
  })

  it('shows "No project" as a row like another, linked to its page since it has no Stats tab', () => {
    const markup = render([row(), row({ project: null, share: 0.4, sessions: 1 })])

    expect(markup).toMatch(/<a [^>]*href="\/projects\/none"[^>]*>No project<\/a>/)
    const text = rowText(markup, 'No project')
    expect(text).toContain('40.0%')
    expect(text).toContain('1 session')
    expect(text).not.toContain('1 sessions')
  })

  it('marks an estimated cost and the calls of unknown models', () => {
    const text = rowText(
      render([row({ cost: { kind: 'estimated', usd: 2, unknown_calls: 3 } })]),
      'my-app',
    )

    expect(text).toContain('~$2.0000 +?')
  })

  it('shows no Share when there is none to give, and keeps the rows in the order given', () => {
    const markup = render([
      row({ project: { id: 1, name: 'first' }, share: null }),
      row({ project: { id: 2, name: 'second' }, share: 0.0004 }),
    ])

    expect(rowText(markup, 'first')).not.toContain('%')
    expect(rowText(markup, 'second')).toContain('0.0%')
    expect(markup.indexOf('first')).toBeLessThan(markup.indexOf('second'))
  })

  it('says so when no project cost anything in the Period', () => {
    const markup = render([])

    expect(markup).toMatch(/<h2[^>]*>Top projects by cost<\/h2>/)
    expect(markup).toContain('No project has cost anything in this period')
  })
})
