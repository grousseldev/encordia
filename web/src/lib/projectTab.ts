// The tabs of a project page and the `?tab=` value that names one (milestone
// 7c, spec #214; the four tabs, spec #236): "Overview" (Repository, Terminals,
// Templates) is the default, "Workflows" lists the project's Workflows,
// "Sessions" its sessions table and "Stats" shows its cost over time. The
// page reads the URL with `projectTab`, the view draws its tab bar from
// `PROJECT_TABS`.

export type ProjectTab = 'overview' | 'workflows' | 'sessions' | 'stats'

/** Each tab and its label, in tab bar order. */
export const PROJECT_TABS: [ProjectTab, string][] = [
  ['overview', 'Overview'],
  ['workflows', 'Workflows'],
  ['sessions', 'Sessions'],
  ['stats', 'Stats'],
]

/** The tab a `?tab=` value names. Any other value (none included) is
 * Overview, and so is every value on a page with no tab bar ("No project",
 * which shows its sessions directly). */
export function projectTab(param: string | null, hasTabs: boolean): ProjectTab {
  const named = PROJECT_TABS.find(([tab]) => tab === param)
  return hasTabs && named !== undefined ? named[0] : 'overview'
}
