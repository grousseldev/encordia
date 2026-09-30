import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import { workflowDetail } from '../test-data'
import { WorkflowHeader } from './WorkflowHeader'

function render(workflow: WorkflowDetail) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <WorkflowHeader workflow={workflow} projectLabel="my-app" />
    </MemoryRouter>,
  )
}

describe('WorkflowHeader', () => {
  it('shows the name, the directory, the status and the start date', () => {
    const markup = render(
      workflowDetail({
        name: 'Release 1.2',
        cwd: '/Users/demo/code/my-app-feat-x',
        status: 'running',
        started_at: '2026-01-01T10:00:00Z',
      }),
    )

    expect(markup).toContain('>Release 1.2<')
    expect(markup).toContain('/Users/demo/code/my-app-feat-x')
    expect(markup).toContain('>running<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
  })

  it("links the template's page and the project page", () => {
    const markup = render(workflowDetail({ project_id: 7, template_name: 'feature' }))

    expect(markup).toContain('href="/projects/7/templates/feature"')
    expect(markup).toContain('href="/projects/7"')
    expect(markup).toContain('my-app')
  })

  it('shows the end date once the Workflow ended', () => {
    const markup = render(
      workflowDetail({ status: 'done', ended_at: '2026-01-01T11:30:00Z' }),
    )

    expect(markup).toContain(new Date('2026-01-01T11:30:00Z').toLocaleString())
  })

  it('says who stopped a stopped Workflow', () => {
    const byUser = render(workflowDetail({ status: 'stopped', stop_reason: 'user' }))
    const byServe = render(workflowDetail({ status: 'stopped', stop_reason: 'serve' }))

    expect(byUser).toContain('>stopped<')
    expect(byUser).toContain('stop requested by you')
    expect(byServe).toContain('serve was stopped')
    expect(byServe).not.toContain('stop requested by you')
  })

  it('gives no stop reason to a Workflow that was not stopped', () => {
    const markup = render(workflowDetail({ status: 'failed', stop_reason: null }))

    expect(markup).not.toContain('stop requested by')
    expect(markup).not.toContain('serve was stopped')
  })
})
