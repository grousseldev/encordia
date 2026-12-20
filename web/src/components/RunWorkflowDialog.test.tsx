import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Step } from '../bindings/Step'
import type { RunTemplate } from '../lib/workflowRun'
import { repositoryStatus, startPoint, templateStep } from '../test-data'
import { RunWorkflowDialog } from './RunWorkflowDialog'

function render(error: string | null = null, steps: Step[] = []) {
  return renderTemplate({ state: 'ready', inputs: [], steps, startFrom: null }, error)
}

function renderTemplate(template: RunTemplate, error: string | null = null) {
  return renderToStaticMarkup(
    <RunWorkflowDialog
      templateName="feature"
      root="/work/app"
      worktrees={[]}
      worktreeReads={{
        statuses: [repositoryStatus()],
        repositoryError: null,
        startPoints: [startPoint()],
        startPointsError: null,
      }}
      template={template}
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
    const markup = renderTemplate({ state: 'loading' })

    expect(markup).toContain('Loading the template')
    expect(markup).not.toContain('aria-label="Workflow name"')
  })

  it('shows the errors of a template that became invalid instead of the form', () => {
    const markup = renderTemplate({
      state: 'invalid',
      errors: [{ line: 4, message: 'unknown key "skils"' }],
    })

    expect(markup).toContain('line 4')
    expect(markup).toContain('unknown key')
    expect(markup).not.toContain('Loading the template')
    expect(markup).not.toContain('aria-label="Workflow name"')
  })

  it('says why a template that cannot be read has no form', () => {
    const markup = renderTemplate({ state: 'unavailable', message: 'This template is gone.' })

    expect(markup).toContain('role="alert"')
    expect(markup).toContain('This template is gone.')
    expect(markup).not.toContain('Loading the template')
    expect(markup).not.toContain('aria-label="Workflow name"')
  })

  it('asks the Workflow inputs of the template it read', () => {
    const markup = renderTemplate({
      state: 'ready',
      inputs: [{ id: 'branch', question: 'The branch to start from' }],
      steps: [],
      startFrom: null,
    })

    expect(markup).toContain('The branch to start from')
    expect(markup.match(/<textarea/g)).toHaveLength(1)
  })
})
