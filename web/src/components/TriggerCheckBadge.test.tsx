import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import { TriggerCheckBadge } from './TriggerCheckBadge'

function render(check: Parameters<typeof TriggerCheckBadge>[0]['check']) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <TriggerCheckBadge check={check} />
    </MemoryRouter>,
  )
}

describe('TriggerCheckBadge', () => {
  it('says the session is a trigger check, linked to the trigger page', () => {
    const markup = render({ project_id: 12, name: 'rebase-my-prs' })

    expect(markup).toContain('trigger check')
    expect(markup).toContain('href="/projects/12/triggers/rebase-my-prs"')
  })

  it('escapes a name that looks like markup', () => {
    const markup = render({ project_id: 12, name: '<b>x</b>' })

    expect(markup).not.toContain('<b>x</b>')
  })

  it('renders nothing for a session that is no trigger check', () => {
    expect(render(null)).toBe('')
  })
})
