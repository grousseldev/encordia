import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import { WorkflowBadge } from './WorkflowBadge'

function render(workflow: Parameters<typeof WorkflowBadge>[0]['workflow']) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <WorkflowBadge workflow={workflow} />
    </MemoryRouter>,
  )
}

describe('WorkflowBadge', () => {
  it('shows the Workflow name and the step id, linked to the Workflow page', () => {
    const markup = render({ id: 7, name: 'Release run', step_id: 'implement', item_id: null })

    expect(markup).toContain('Workflow Release run · step implement')
    expect(markup).toContain('href="/workflows/7"')
  })

  it('names the item when the link has one', () => {
    const markup = render({ id: 7, name: 'Release run', step_id: 'implement', item_id: 't42' })

    expect(markup).toContain('Workflow Release run · step implement · item t42')
  })

  it('escapes a name that looks like markup', () => {
    const markup = render({ id: 7, name: '<b>x</b>', step_id: 's', item_id: null })

    expect(markup).not.toContain('<b>x</b>')
    expect(markup).toContain('&lt;b&gt;x&lt;/b&gt;')
  })

  it('renders nothing for a session no step ran', () => {
    expect(render(null)).toBe('')
  })
})
