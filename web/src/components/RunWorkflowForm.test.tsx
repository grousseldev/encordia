import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Step } from '../bindings/Step'
import type { WorkflowInput } from '../bindings/WorkflowInput'
import type { WorkflowWorktreeReads } from '../lib/workflowWorktree'
import { repositoryStatus, startPoint, templateStep } from '../test-data'
import { RunWorkflowForm } from './RunWorkflowForm'

const readyToStart: WorkflowWorktreeReads = {
  statuses: [repositoryStatus()],
  repositoryError: null,
  startPoints: [startPoint({ ref: 'origin/main' })],
  startPointsError: null,
}

function render(
  error: string | null = null,
  steps: Step[] = [],
  inputs: WorkflowInput[] = [],
  reads: WorkflowWorktreeReads = readyToStart,
  startFrom: string | null = null,
) {
  return renderToStaticMarkup(
    <RunWorkflowForm
      templateName="feature"
      root="/Users/demo/code/my-app"
      worktrees={[{ name: 'feat-x', path: '/Users/demo/code/my-app-feat-x' }]}
      inputs={inputs}
      steps={steps}
      worktreeReads={reads}
      startFrom={startFrom}
      now={new Date(2026, 0, 5, 9, 7)}
      error={error}
      pending={false}
      onSubmit={() => {}}
      onCancel={() => {}}
    />,
  )
}

describe('RunWorkflowForm', () => {
  it('replaces the directory choice by the fixed Workflow worktree line for a template with a Start ref', () => {
    const markup = render(null, [], [], readyToStart, 'origin/{{source}}')

    expect(markup).toContain('Workflow worktree from')
    expect(markup).toContain('origin/{{source}}')
    expect(markup).not.toContain('Working directory')
    expect(markup).not.toContain('<select')
  })

  it('keeps the directory choice for a template with no Start ref', () => {
    const markup = render()

    expect(markup).toContain('Working directory')
    expect(markup).not.toContain('Workflow worktree from')
  })

  it('shows the name the server will generate as the optional name field placeholder', () => {
    const markup = render()

    expect(markup).toContain('placeholder="feature 2026-01-05 09:07"')
    expect(markup).toContain('aria-label="Workflow name"')
  })

  it('offers the project root, then its worktrees, as working directories', () => {
    const markup = render()

    expect(markup).toContain('value="/Users/demo/code/my-app"')
    expect(markup).toContain('value="/Users/demo/code/my-app-feat-x"')
    expect(markup.indexOf('value="/Users/demo/code/my-app"')).toBeLessThan(
      markup.indexOf('value="/Users/demo/code/my-app-feat-x"'),
    )
    expect(markup).toContain('worktree feat-x')
  })

  it('has a Run button, and no message before a refusal', () => {
    const markup = render()

    expect(markup).toContain('>Run<')
    expect(markup).not.toContain('role="alert"')
  })

  it("shows the server's refusal under the form, line breaks kept and never as HTML", () => {
    const message = 'template "feature" is invalid\n  line 4: unknown key `<b>skils</b>`'

    const markup = render(message)

    expect(markup.indexOf('>Run<')).toBeLessThan(markup.indexOf('role="alert"'))
    expect(markup).toContain('template &quot;feature&quot; is invalid\n  line 4: unknown key `&lt;b&gt;skils&lt;/b&gt;`')
    expect(markup).not.toContain('<b>')
    expect(markup).toMatch(/<pre[^>]*role="alert"|role="alert"[^>]*>/)
  })

  it("asks each step's input question in a multi-line field, in the template's step order", () => {
    const markup = render(null, [
      templateStep({ id: 'grill', input: 'What feature do you want?' }),
      templateStep({ id: 'plan' }),
      templateStep({ id: 'ship', input: 'Which <b>branch</b>?' }),
    ])

    expect(markup.match(/<textarea/g)).toHaveLength(2)
    expect(markup).toContain('What feature do you want?')
    expect(markup).toContain('Which &lt;b&gt;branch&lt;/b&gt;?')
    expect(markup.indexOf('What feature do you want?')).toBeLessThan(
      markup.indexOf('Which &lt;b&gt;branch&lt;/b&gt;?'),
    )
    expect(markup.indexOf('aria-label="Workflow name"')).toBeLessThan(
      markup.indexOf('What feature do you want?'),
    )
    expect(markup.indexOf('What feature do you want?')).toBeLessThan(markup.indexOf('>Run<'))
  })

  it('has no field when no step asks for an input', () => {
    const markup = render(null, [templateStep({ id: 'grill' }), templateStep({ id: 'plan' })])

    expect(markup).not.toContain('<textarea')
  })

  it("asks each Workflow input's question first, in the template's order, then the step inputs", () => {
    const markup = render(
      null,
      [templateStep({ id: 'grill', input: 'What feature do you want?' })],
      [
        { id: 'branch', question: 'The <i>branch</i> to start from' },
        { id: 'idea', question: 'The feature to build' },
      ],
    )

    expect(markup.match(/<textarea/g)).toHaveLength(3)
    const order = [
      'aria-label="Workflow name"',
      'The &lt;i&gt;branch&lt;/i&gt; to start from',
      'The feature to build',
      'What feature do you want?',
      '>Run<',
    ].map((text) => markup.indexOf(text))
    expect(order.every((at) => at >= 0)).toBe(true)
    expect([...order].sort((a, b) => a - b)).toEqual(order)
  })

  it('has a field for a Workflow input when no step asks for one', () => {
    const markup = render(
      null,
      [templateStep({ id: 'plan' })],
      [{ id: 'branch', question: 'Which branch?' }],
    )

    expect(markup.match(/<textarea/g)).toHaveLength(1)
    expect(markup).toContain('Which branch?')
  })

  it('offers a new Workflow worktree after the existing directories', () => {
    const markup = render()

    expect(markup).toContain('New Workflow worktree')
    expect(markup).not.toMatch(/<option[^>]*value="new-workflow-worktree"[^>]*disabled/)
    expect(markup.indexOf('value="/Users/demo/code/my-app-feat-x"')).toBeLessThan(
      markup.indexOf('value="new-workflow-worktree"'),
    )
  })

  it('shows "Start from" only once the choice is selected', () => {
    expect(render()).not.toContain('Start from')
  })

  const startPointsFailure = 'Could not read the start points: git timed out after 5 s'
  const unavailable = (reason: string) => ({
    statuses: [repositoryStatus({ state: 'unavailable', reason })],
    startPoints: [],
  })

  it.each([
    [
      'no start point is clean',
      { startPoints: [startPoint({ clean: false, reason: 'no upstream' })] },
    ],
    ['no git repository', unavailable('no git repository')],
    ['git was not found on the PATH', unavailable('git was not found on the PATH')],
    ['not a git working tree', unavailable('not a git working tree')],
    [startPointsFailure, { startPoints: null, startPointsError: startPointsFailure }],
  ])('disables the choice and states why: %s', (reason, overrides) => {
    const markup = render(null, [], [], { ...readyToStart, ...overrides })

    expect(markup).toMatch(/<option[^>]*value="new-workflow-worktree"[^>]*disabled/)
    expect(markup).toContain('New Workflow worktree (unavailable)')
    expect(markup).toContain(`New Workflow worktree: ${reason}`)
  })
})
