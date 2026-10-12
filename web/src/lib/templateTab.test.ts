import { describe, expect, it } from 'vitest'
import { templateTab } from './templateTab'

describe('templateTab', () => {
  it('is Steps by default and for an unknown value', () => {
    expect(templateTab(null)).toBe('steps')
    expect(templateTab('steps')).toBe('steps')
    expect(templateTab('stats')).toBe('steps')
  })

  it('is Workflows for ?tab=workflows', () => {
    expect(templateTab('workflows')).toBe('workflows')
  })
})
