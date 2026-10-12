import { describe, expect, it } from 'vitest'
import { projectTab } from './projectTab'

describe('projectTab', () => {
  it('is Overview by default and for an unknown value', () => {
    expect(projectTab(null, true)).toBe('overview')
    expect(projectTab('overview', true)).toBe('overview')
    expect(projectTab('terminals', true)).toBe('overview')
  })

  it('is Stats for ?tab=stats', () => {
    expect(projectTab('stats', true)).toBe('stats')
  })

  it('is Overview for ?tab=stats on a page with no Stats tab', () => {
    expect(projectTab('stats', false)).toBe('overview')
  })
})
