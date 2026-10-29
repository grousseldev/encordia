import { describe, expect, it } from 'vitest'
import { templateStep } from '../test-data'
import { runTemplate, workflowRun } from './workflowRun'

describe('workflowRun', () => {
  const steps = [
    templateStep({ id: 'grill', input: 'What feature?' }),
    templateStep({ id: 'plan' }),
    templateStep({ id: 'ship', input: 'Which branch?' }),
  ]

  it('sends what was typed under the id of the step that asked, exactly as typed', () => {
    const run = workflowRun(
      '/work/app',
      ' my run ',
      { inputs: [], texts: {} },
      { steps, texts: { grill: '  dark mode\n\n', ship: '' } },
    )

    expect(run).toEqual({
      cwd: '/work/app',
      name: 'my run',
      inputs: { grill: '  dark mode\n\n', ship: '' },
    })
  })

  it('leaves `inputs` out when no step asks, so the launch is unchanged', () => {
    const run = workflowRun(
      '/work/app',
      '',
      { inputs: [], texts: {} },
      { steps: [templateStep({ id: 'plan' })], texts: {} },
    )

    expect(run).toEqual({ cwd: '/work/app' })
  })

  it('sends the Workflow inputs under their ids, exactly as typed, next to the step inputs', () => {
    const inputs = [
      { id: 'branch', question: 'The branch to start from' },
      { id: 'idea', question: 'The feature to build' },
    ]

    const run = workflowRun(
      '/work/app',
      '',
      { inputs, texts: { branch: ' main\n', idea: 'dark mode' } },
      { steps, texts: { grill: 'x', ship: 'y' } },
    )

    expect(run).toEqual({
      cwd: '/work/app',
      workflowInputs: { branch: ' main\n', idea: 'dark mode' },
      inputs: { grill: 'x', ship: 'y' },
    })
  })

  it('sends an input never touched as an empty text, which the server refuses', () => {
    const run = workflowRun(
      '/work/app',
      '',
      { inputs: [{ id: 'branch', question: 'The branch?' }], texts: {} },
      { steps: [templateStep({ id: 'plan' })], texts: {} },
    )

    expect(run).toEqual({ cwd: '/work/app', workflowInputs: { branch: '' } })
  })
})

describe('runTemplate', () => {
  const detail = {
    name: 'feature',
    description: null,
    errors: [],
    inputs: [],
    warnings: [],
    in_repository: true,
  }
  const inputs = [{ id: 'branch', question: 'The branch?' }]

  it('loads until the detail answers, and gives the steps of a valid template', () => {
    const steps = [templateStep({ id: 'grill', input: 'What feature?' })]

    expect(runTemplate(undefined, false)).toEqual({ state: 'loading' })
    expect(runTemplate({ found: true, detail: { ...detail, steps } }, false)).toEqual({
      state: 'ready',
      inputs: [],
      steps,
    })
  })

  it('gives the inputs the template declares, with its steps', () => {
    const steps = [templateStep({ id: 'plan' })]

    expect(runTemplate({ found: true, detail: { ...detail, inputs, steps } }, false)).toEqual({
      state: 'ready',
      inputs,
      steps,
    })
  })

  it('never stays loading: a failed read, a gone template and an invalid one each say why', () => {
    const errors = [{ line: 3, message: 'unknown key "skils"' }]

    expect(runTemplate(undefined, true).state).toBe('unavailable')
    expect(runTemplate({ found: false }, false).state).toBe('unavailable')
    expect(runTemplate({ found: true, detail: { ...detail, steps: null, errors } }, false)).toEqual({
      state: 'invalid',
      errors,
    })
  })

  it('cannot run a template only the Archive still knows, whatever its last frozen steps', () => {
    const steps = [templateStep({ id: 'plan' })]

    expect(
      runTemplate({ found: true, detail: { ...detail, steps, in_repository: false } }, false).state,
    ).toBe('unavailable')
  })

  it('keeps the last answer when a later read fails', () => {
    const steps = [templateStep({ id: 'plan' })]

    expect(runTemplate({ found: true, detail: { ...detail, steps } }, true)).toEqual({
      state: 'ready',
      inputs: [],
      steps,
    })
  })
})
