import { describe, expect, it } from 'vitest'
import { templateStep } from '../test-data'
import { workflowRun } from './workflowRun'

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
