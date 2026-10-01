import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { RunWorkflowDialog } from './RunWorkflowDialog'

function render(error: string | null = null) {
  return renderToStaticMarkup(
    <RunWorkflowDialog
      templateName="feature"
      root="/work/app"
      worktrees={[]}
      error={error}
      pending={false}
      onSubmit={() => {}}
      onClose={() => {}}
    />,
  )
}

describe('RunWorkflowDialog', () => {
  it("is a modal titled with the template, holding the template page's launch form", () => {
    const markup = render()

    expect(markup).toContain('role="dialog"')
    expect(markup).toContain('aria-modal="true"')
    expect(markup).toContain('Run feature')
    expect(markup).toContain('aria-label="Workflow name"')
    expect(markup).toContain('/work/app')
  })

  it("shows the server's refusal inside the modal", () => {
    expect(render('this template cannot run yet')).toContain('this template cannot run yet')
  })
})
