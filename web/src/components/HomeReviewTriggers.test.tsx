import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { UpcomingTrigger } from '../lib/upcomingTriggers'
import { triggerRow } from '../test-data'
import { HomeReviewTriggers } from './HomeReviewTriggers'

function render(rows: UpcomingTrigger[]) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <HomeReviewTriggers rows={rows} />
    </MemoryRouter>,
  )
}

const row: UpcomingTrigger = {
  project: { id: 12, name: 'my-app' },
  trigger: triggerRow({ name: 'nightly', kind: 'cron', template: 'deps', state: 'needs_review' }),
}

describe('HomeReviewTriggers', () => {
  it('shows a row with its name, project, kind and template', () => {
    const markup = render([row])

    expect(markup).toMatch(/<h2[^>]*>Triggers needing review<\/h2>/)
    expect(markup).toContain('nightly')
    expect(markup).toContain('my-app')
    expect(markup).toContain('cron')
    expect(markup).toContain('deps')
  })

  it('links the name and the project to the project page, never to a Trigger page', () => {
    const markup = render([row])

    expect(markup).toMatch(/<a [^>]*href="\/projects\/12"[^>]*>nightly<\/a>/)
    expect(markup).toMatch(/<a [^>]*href="\/projects\/12"[^>]*>my-app<\/a>/)
    expect(markup).not.toContain('/triggers/')
    expect(markup).not.toContain('<button')
    expect(markup).not.toContain('Next ')
  })

  it('keeps the rows in the order given', () => {
    const markup = render([
      { project: { id: 1, name: 'one' }, trigger: triggerRow({ name: 'first-one' }) },
      { project: { id: 2, name: 'two' }, trigger: triggerRow({ name: 'second-one' }) },
    ])

    expect(markup.indexOf('first-one')).toBeLessThan(markup.indexOf('second-one'))
  })

  it('carries the amber classes of the needs review badge', () => {
    expect(render([row])).toMatch(/class="[^"]*bg-warning\/15[^"]*text-warning[^"]*"/)
  })

  it('renders nothing when the list is empty', () => {
    expect(render([])).toBe('')
  })
})
