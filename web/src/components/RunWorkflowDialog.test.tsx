import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Step } from '../bindings/Step'
import { templateStep } from '../test-data'
import { RunWorkflowDialog } from './RunWorkflowDialog'

function render(error: string | null = null, steps: Step[] | null = []) {
  return renderToStaticMarkup(
    <RunWorkflowDialog
      templateName="feature"
      root="/work/app"
      worktrees={[]}
      steps={steps}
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
    expect(render('a skill is gone')).toContain('a skill is gone')
  })

  it("holds a field for each step's input question", () => {
    const markup = render(null, [
      templateStep({ id: 'grill', input: 'What feature do you want?' }),
      templateStep({ id: 'plan' }),
    ])

    expect(markup.match(/<textarea/g)).toHaveLength(1)
    expect(markup).toContain('What feature do you want?')
  })

  it('has no field for a template whose steps ask for nothing', () => {
    expect(render(null, [templateStep({ id: 'plan' })])).not.toContain('<textarea')
  })

  it("waits for the template's steps before offering the form", () => {
    const markup = render(null, null)

    expect(markup).toContain('Loading the template')
    expect(markup).not.toContain('aria-label="Workflow name"')
  })
})
