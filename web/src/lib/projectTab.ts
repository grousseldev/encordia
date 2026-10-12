// The tabs of a project page and the `?tab=` value that names one (milestone
// 7c, spec #214): "Overview" is today's page and the default, "Stats" shows
// the project's cost over time. The page reads the URL with `projectTab`,
// the view draws its tab bar from `PROJECT_TABS`.

export type ProjectTab = 'overview' | 'stats'

/** Each tab and its label, in tab bar order. */
export const PROJECT_TABS: [ProjectTab, string][] = [
  ['overview', 'Overview'],
  ['stats', 'Stats'],
]

/** The tab a `?tab=` value names. Any other value (none included) is
 * Overview, and so is `stats` on a page with no Stats tab ("No project"). */
export function projectTab(param: string | null, hasStats: boolean): ProjectTab {
  return param === 'stats' && hasStats ? 'stats' : 'overview'
}
