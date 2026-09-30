import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { describe, expect, it } from 'vitest'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { workflowStepRow } from '../test-data'
import { WorkflowStepPanel } from './WorkflowStepPanel'

function render(row: WorkflowStepRow) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <WorkflowStepPanel row={row} />
    </MemoryRouter>,
  )
}

describe('WorkflowStepPanel', () => {
  it('shows the step, its status and its dates', () => {
    const markup = render(
      workflowStepRow({
        step: { id: 'implement' },
        status: 'done',
        started_at: '2026-01-01T10:00:00Z',
        ended_at: '2026-01-01T10:05:00Z',
      }),
    )

    expect(markup).toContain('>implement<')
    expect(markup).toContain('>done<')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
    expect(markup).toContain(new Date('2026-01-01T10:05:00Z').toLocaleString())
  })

  it("links the step's session to its page", () => {
    const markup = render(
      workflowStepRow({ session: { source: 'claude-code', session_id: 'abc-123' } }),
    )

    expect(markup).toContain('href="/sessions/claude-code/abc-123"')
  })

  it('says the step has no session while it has none', () => {
    const markup = render(workflowStepRow({ session: null }))

    expect(markup).toContain('No session yet')
    expect(markup).not.toContain('href="/sessions')
  })

  it('renders the deliverable as preformatted plain text, never as HTML', () => {
    const markup = render(
      workflowStepRow({ deliverable: 'Spec:\n<script>alert("deliverable")</script> <b>bold</b>' }),
    )

    expect(markup).not.toContain('<script')
    expect(markup).not.toContain('<b>')
    expect(markup).toContain('&lt;script&gt;alert(&quot;deliverable&quot;)&lt;/script&gt;')
    expect(markup).toContain('&lt;b&gt;bold&lt;/b&gt;')
    expect(markup).toContain('<pre')
    expect(markup).toContain('Spec:\n')
  })

  it('renders the failure reason as plain text, never as HTML', () => {
    const markup = render(
      workflowStepRow({ status: 'failed', failure: 'exit code 1 <img src=x onerror=alert(1)>' }),
    )

    expect(markup).not.toContain('<img')
    expect(markup).toContain('exit code 1 &lt;img src=x onerror=alert(1)&gt;')
  })

  it('says so when there is no deliverable yet and shows no failure section for a step that did not fail', () => {
    const markup = render(workflowStepRow({ status: 'running', deliverable: null, failure: null }))

    expect(markup).toContain('No deliverable yet')
    expect(markup).not.toContain('Failure')
  })
})
