import { describe, expect, it } from 'vitest'
import { terminalPanelTab, terminalPanelTabs } from './terminalPanelTab'

describe('terminalPanelTab', () => {
  it('opens the tab a ?tab= value names', () => {
    expect(terminalPanelTab('diff', false)).toBe('diff')
    expect(terminalPanelTab('usage', false)).toBe('usage')
    expect(terminalPanelTab('step', true)).toBe('step')
  })

  it('is Usage for no value or an unknown one on a plain Terminal', () => {
    expect(terminalPanelTab(null, false)).toBe('usage')
    expect(terminalPanelTab('nope', false)).toBe('usage')
  })

  it('is Step for no value or an unknown one on a step Terminal', () => {
    expect(terminalPanelTab(null, true)).toBe('step')
    expect(terminalPanelTab('nope', true)).toBe('step')
  })

  it('never opens Step on a plain Terminal', () => {
    expect(terminalPanelTab('step', false)).toBe('usage')
  })

  it('draws Step first on a step Terminal only, then Usage and Diff', () => {
    expect(terminalPanelTabs(true).map(([, label]) => label)).toEqual(['Step', 'Usage', 'Diff'])
    expect(terminalPanelTabs(false).map(([, label]) => label)).toEqual(['Usage', 'Diff'])
  })
})
