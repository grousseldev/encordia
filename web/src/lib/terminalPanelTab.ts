// The tabs of the Terminal control screen's session panel and the `?tab=`
// value that names one: the current session's Usage, or the Directory diff
// of its working tree (spec #298).

/** The tabs of the panel. */
export type TerminalPanelTab = 'usage' | 'diff'

/** Each tab and its label, in tab bar order. */
export const TERMINAL_PANEL_TABS: [TerminalPanelTab, string][] = [
  ['usage', 'Usage'],
  ['diff', 'Diff'],
]

/** The tab a `?tab=` value names; any other value (none included) is
 * Usage, the default. */
export function terminalPanelTab(param: string | null): TerminalPanelTab {
  return TERMINAL_PANEL_TABS.find(([value]) => value === param)?.[0] ?? 'usage'
}
