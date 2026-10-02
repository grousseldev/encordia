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

describe('stepClickPath, an item of a repeated step', () => {
  const running = { id: 't1', state: 'running' } as const

  it("goes to the Terminal page of the current item's running Terminal", () => {
    const row = workflowStepRow({ terminal: running, current_item: 't2' })

    expect(stepClickPath(row, 't2')).toBe('/terminals/t1')
  })

  it("opens the panel of any other item, whose own Terminal is not the step's running one", () => {
    const row = workflowStepRow({ terminal: running, current_item: 't2' })

    expect(stepClickPath(row, 't1')).toBeNull()
    expect(stepClickPath(row, 't3')).toBeNull()
  })

  it('opens the panel of the current item when its Terminal is not running', () => {
    expect(
      stepClickPath(workflowStepRow({ terminal: { id: 't1', state: 'exited' }, current_item: 't2' }), 't2'),
    ).toBeNull()
    expect(stepClickPath(workflowStepRow({ terminal: null, current_item: 't2' }), 't2')).toBeNull()
  })
})
