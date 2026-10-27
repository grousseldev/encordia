// The tabs of the session page's side panel and the `?tab=` value that names
// one (spec #298): an agent's detail or the session summary, or the
// Directory diff of the session's working tree.

/** The tabs of the panel. */
export type SessionPanelTab = 'details' | 'diff'

/** Each tab and its label, in tab bar order. */
export const SESSION_PANEL_TABS: [SessionPanelTab, string][] = [
  ['details', 'Details'],
  ['diff', 'Diff'],
]

/** The tab a `?tab=` value names; any other value (none included) is
 * Details, the default. */
export function sessionPanelTab(param: string | null): SessionPanelTab {
  return SESSION_PANEL_TABS.find(([value]) => value === param)?.[0] ?? 'details'
}
