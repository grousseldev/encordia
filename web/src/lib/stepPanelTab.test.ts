import { describe, expect, it } from 'vitest'
import { STEP_PANEL_TABS, stepPanelTab } from './stepPanelTab'

describe('stepPanelTab', () => {
  it('opens the tab a ?tab= value names, Diff included', () => {
    expect(stepPanelTab('session')).toBe('session')
    expect(stepPanelTab('usage')).toBe('usage')
    expect(stepPanelTab('diff')).toBe('diff')
  })

  it('is Overview for no value or an unknown one', () => {
    expect(stepPanelTab(null)).toBe('overview')
    expect(stepPanelTab('nope')).toBe('overview')
  })

  it('draws Diff after Overview, Session and Usage', () => {
    expect(STEP_PANEL_TABS.map(([, label]) => label)).toEqual(['Overview', 'Session', 'Usage', 'Diff'])
  })
})
