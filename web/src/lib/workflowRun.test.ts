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
    const run = workflowRun('/work/app', ' my run ', steps, { grill: '  dark mode\n\n', ship: '' })

    expect(run).toEqual({
      cwd: '/work/app',
      name: 'my run',
      inputs: { grill: '  dark mode\n\n', ship: '' },
    })
  })

  it('leaves `inputs` out when no step asks, so the launch is unchanged', () => {
    const run = workflowRun('/work/app', '', [templateStep({ id: 'plan' })], {})

    expect(run).toEqual({ cwd: '/work/app' })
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

  it('loads until the detail answers, and gives the steps of a valid template', () => {
    const steps = [templateStep({ id: 'grill', input: 'What feature?' })]

    expect(runTemplate(undefined, false)).toEqual({ state: 'loading' })
    expect(runTemplate({ found: true, detail: { ...detail, steps } }, false)).toEqual({
      state: 'ready',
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
      steps,
    })
  })
})
