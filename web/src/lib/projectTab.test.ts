import { describe, expect, it } from 'vitest'
import { PROJECT_TABS, projectTab } from './projectTab'

describe('projectTab', () => {
  it('is Overview by default and for an unknown value', () => {
    expect(projectTab(null, true)).toBe('overview')
    expect(projectTab('overview', true)).toBe('overview')
    expect(projectTab('terminals', true)).toBe('overview')
  })

  it('names Workflows, Sessions and Stats by their ?tab= value', () => {
    expect(projectTab('workflows', true)).toBe('workflows')
    expect(projectTab('sessions', true)).toBe('sessions')
    expect(projectTab('stats', true)).toBe('stats')
    expect(projectTab('context', true)).toBe('context')
  })

  it('is Overview for every other tab on a page with no tabs ("No project")', () => {
    expect(projectTab('workflows', false)).toBe('overview')
    expect(projectTab('sessions', false)).toBe('overview')
    expect(projectTab('stats', false)).toBe('overview')
    expect(projectTab('context', false)).toBe('overview')
  })

  it('draws the tab bar as Overview, Workflows, Stats, Sessions, Project context', () => {
    expect(PROJECT_TABS).toEqual([
      ['overview', 'Overview'],
      ['workflows', 'Workflows'],
      ['stats', 'Stats'],
      ['sessions', 'Sessions'],
      ['context', 'Project context'],
    ])
  })
})
