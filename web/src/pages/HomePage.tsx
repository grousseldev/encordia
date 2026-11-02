// The `/` route (spec #344, milestone 4a): the Home, the page that covers
// every project. Its Activity (ticket #348) is the figures of a Period of 7
// or 30 days, kept in the URL as `?period=30d`; the browser gives the server
// the Period's bounds in its time zone and the server does every sum. The
// Workflows in progress and the top projects come with the next tickets.

import { useQuery } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { HomeActivity } from '../components/HomeActivity'
import { activityPeriod, periodBounds, type ActivityPeriod } from '../lib/activityPeriod'
import { activityQuery } from '../lib/api'

export function HomePage() {
  const [searchParams, setSearchParams] = useSearchParams()
  const period = activityPeriod(searchParams.get('period'))
  // Read at each render, so the bounds follow the day the page is left open
  // through; they are the same all day, hence one query.
  const { from, to } = periodBounds(period)
  const { data, error } = useQuery(activityQuery(from, to))

  function setPeriod(next: ActivityPeriod) {
    setSearchParams(
      (previous) => {
        const params = new URLSearchParams(previous)
        if (next === '7d') params.delete('period')
        else params.set('period', next)
        return params
      },
      { replace: true },
    )
  }

  return (
    <main className="mx-auto max-w-5xl p-8">
      <h1 className="text-2xl font-semibold">Home</h1>
      <HomeActivity
        period={period}
        onPeriod={setPeriod}
        activity={data ?? null}
        error={error === null ? null : error.message}
      />
    </main>
  )
}
