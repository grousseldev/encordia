import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { workflowRow } from '../test-data'
import { ProjectWorkflows } from './ProjectWorkflows'

function render(workflows: WorkflowRow[] | null) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <ProjectWorkflows workflows={workflows} />
    </MemoryRouter>,
  )
}

describe('ProjectWorkflows', () => {
  it('lists each Workflow: name linking to its page, template, status and launch date', () => {
    const markup = render([
      workflowRow({
        id: 7,
        name: 'Release 1.2',
        template_name: 'feature',
        status: 'waiting',
        started_at: '2026-01-01T10:00:00Z',
      }),
    ])

    expect(markup).toContain('href="/workflows/7"')
    expect(markup).toContain('>Release 1.2<')
    expect(markup).toContain('>feature<')
    expect(markup).toContain('>waiting<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
  })

  it('keeps the order it is given, which is newest first', () => {
    const markup = render([
      workflowRow({ id: 2, name: 'second run' }),
      workflowRow({ id: 1, name: 'first run' }),
    ])

    expect(markup.indexOf('second run')).toBeLessThan(markup.indexOf('first run'))
  })

  it('shows every status of a Workflow as its own word', () => {
    const markup = render(
      (['running', 'waiting', 'failed', 'stopped', 'done'] as const).map((status, id) =>
        workflowRow({ id, status }),
      ),
    )

    for (const status of ['running', 'waiting', 'failed', 'stopped', 'done']) {
      expect(markup).toContain(`>${status}<`)
    }
  })

  it('points to the Overview tab to run a template when there is no Workflow yet', () => {
    const markup = render([])

    expect(markup).toContain('No workflow yet. Run a template from the Overview tab.')
    expect(markup).not.toContain('<ul')
  })

  it('says it is loading while the list is not known yet', () => {
    const markup = render(null)

    expect(markup).toContain('Loading workflows')
    expect(markup).not.toContain('No workflow yet')
  })

  it('renders a Workflow name as text, never as HTML', () => {
    const markup = render([workflowRow({ name: '<img src=x onerror=alert(1)>' })])

    expect(markup).not.toContain('<img')
    expect(markup).toContain('&lt;img src=x onerror=alert(1)&gt;')
  })
})
