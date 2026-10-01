import { describe, expect, it } from 'vitest'
import { workflowStepRow } from '../test-data'
import { stepClickPath } from './stepActions'

describe('stepClickPath', () => {
  it("goes straight to the Terminal page of a step whose Terminal is running", () => {
    const row = workflowStepRow({ terminal: { id: 't 1', state: 'running' } })

    expect(stepClickPath(row)).toBe('/terminals/t%201')
  })

  it.each([
    ['an exited Terminal', { terminal: { id: 't1', state: 'exited' } }],
    ['no Terminal', { terminal: null }],
  ] as const)('leaves the click to the panel for a step with %s', (_name, overrides) => {
    expect(stepClickPath(workflowStepRow(overrides))).toBeNull()
  })
})
