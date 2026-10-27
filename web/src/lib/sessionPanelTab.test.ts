import { describe, expect, it } from 'vitest'
import { SESSION_PANEL_TABS, sessionPanelTab } from './sessionPanelTab'

describe('sessionPanelTab', () => {
  it('opens the tab a ?tab= value names', () => {
    expect(sessionPanelTab('diff')).toBe('diff')
    expect(sessionPanelTab('details')).toBe('details')
  })

  it('is Details for no value or an unknown one', () => {
    expect(sessionPanelTab(null)).toBe('details')
    expect(sessionPanelTab('nope')).toBe('details')
  })

  it('draws Diff after Details', () => {
    expect(SESSION_PANEL_TABS.map(([, label]) => label)).toEqual(['Details', 'Diff'])
  })
})
