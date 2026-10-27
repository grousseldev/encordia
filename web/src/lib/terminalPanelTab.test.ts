import { describe, expect, it } from 'vitest'
import { TERMINAL_PANEL_TABS, terminalPanelTab } from './terminalPanelTab'

describe('terminalPanelTab', () => {
  it('opens the tab a ?tab= value names', () => {
    expect(terminalPanelTab('diff')).toBe('diff')
    expect(terminalPanelTab('usage')).toBe('usage')
  })

  it('is Usage for no value or an unknown one', () => {
    expect(terminalPanelTab(null)).toBe('usage')
    expect(terminalPanelTab('nope')).toBe('usage')
  })

  it('draws Diff after Usage', () => {
    expect(TERMINAL_PANEL_TABS.map(([, label]) => label)).toEqual(['Usage', 'Diff'])
  })
})
