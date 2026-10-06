// The tabs of the Workflow page's step panel and the `?tab=` value that
// names one (specs #123, #153). The page reads the URL with `stepPanelTab`,
// the panel draws its tab bar from `STEP_PANEL_TABS`: a new tab is added
// here once.

/** The tabs of the panel: what the run recorded, the session's thread, or
 * what the session used. */
export type StepPanelTab = 'overview' | 'session' | 'usage'

/** Each tab and its label, in tab bar order. */
export const STEP_PANEL_TABS: [StepPanelTab, string][] = [
  ['overview', 'Overview'],
  ['session', 'Session'],
  ['usage', 'Usage'],
]

/** The tab a `?tab=` value names; any other value (none included) is
 * Overview, the default. */
export function stepPanelTab(param: string | null): StepPanelTab {
  return STEP_PANEL_TABS.find(([value]) => value === param)?.[0] ?? 'overview'
}
