import { describe, expect, it } from 'vitest'
import { workflowItemRow, workflowStepRow } from '../test-data'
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
  const repeated = (items: ReturnType<typeof workflowItemRow>[], overrides = {}) =>
    workflowStepRow({ step: { id: 'implement', for_each: 'tickets' }, items, ...overrides })

  it("goes to the Terminal page of the item's own running Terminal, whichever item it is", () => {
    const row = repeated([
      workflowItemRow({ id: 't1', terminal: { id: 'term-1', state: 'running' } }),
      workflowItemRow({ id: 't2' }),
      workflowItemRow({ id: 't3', terminal: { id: 'term-3', state: 'running' } }),
    ])

    expect(stepClickPath(row, 't1')).toBe('/terminals/term-1')
    expect(stepClickPath(row, 't3')).toBe('/terminals/term-3')
  })

  it('opens the panel of an item with no Terminal or an exited one', () => {
    const row = repeated([
      workflowItemRow({ id: 't1', terminal: { id: 'term-1', state: 'exited' } }),
      workflowItemRow({ id: 't2', terminal: null }),
    ])

    expect(stepClickPath(row, 't1')).toBeNull()
    expect(stepClickPath(row, 't2')).toBeNull()
    expect(stepClickPath(row, 'unknown')).toBeNull()
  })

  it("never takes the repeated step's own row for an item's Terminal", () => {
    const row = repeated([workflowItemRow({ id: 't1' }), workflowItemRow({ id: 't2' })], {
      terminal: running,
      current_item: 't2',
    })

    expect(stepClickPath(row, 't1')).toBeNull()
    expect(stepClickPath(row, 't2')).toBeNull()
    expect(stepClickPath(row)).toBeNull()
  })
})
