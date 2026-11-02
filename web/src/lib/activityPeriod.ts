// The Home's Period (milestone 4a, ADR 0034): the last 7 or 30 calendar days,
// today included, in the browser's time zone. The browser only gives the
// server the Period's bounds; every figure is the server's.

/** A Period the Home offers: its `?period=` value. */
export type ActivityPeriod = '7d' | '30d'

/** Each Period and its label, in selector order. */
export const ACTIVITY_PERIODS: [ActivityPeriod, string][] = [
  ['7d', '7 days'],
  ['30d', '30 days'],
]

const DAYS: Record<ActivityPeriod, number> = { '7d': 7, '30d': 30 }

/** The Period a `?period=` value names: any other value (none included) is
 * 7 days. */
export function activityPeriod(param: string | null): ActivityPeriod {
  return param === '30d' ? '30d' : '7d'
}

/** The Period `[from, to)` as RFC 3339 instants: `from` is local midnight of
 * day J − (N − 1), `to` local midnight of the day after `now`'s, each at its
 * own date's offset (so a change of clocks inside the Period is kept). */
export function periodBounds(
  period: ActivityPeriod,
  now: Date = new Date(),
): { from: string; to: string } {
  const from = new Date(now.getFullYear(), now.getMonth(), now.getDate() - (DAYS[period] - 1))
  const to = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1)
  return { from: from.toISOString(), to: to.toISOString() }
}
