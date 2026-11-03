// The `/` route (spec #344, milestone 4a): the Home, the page that covers
// every project. Its "Workflows in progress" block (ticket #347) is read only
// and follows `live.ts`'s events. Its Activity (ticket #348) is the figures of
// a Period of 7 or 30 days, kept in the URL as `?period=30d`; the browser gives
// the server the Period's bounds in its time zone and the server does every
// sum. Its "Top projects by cost" (ticket #350) come in the same answer. Its
// "Subscriptions" block (milestone 4c, ticket #359) comes after them, so
// nothing of 4a moves.

import { useQuery } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { HomeActivity } from '../components/HomeActivity'
import { HomeSubscriptions } from '../components/HomeSubscriptions'
import { HomeTopProjects } from '../components/HomeTopProjects'
import { HomeWorkflows } from '../components/HomeWorkflows'
import { activityPeriod, periodBounds, type ActivityPeriod } from '../lib/activityPeriod'
import { activityQuery, fetchSubscriptions, homeWorkflowsQuery, subscriptionKeys } from '../lib/api'

export function HomePage() {
  const workflows = useQuery(homeWorkflowsQuery())
  const [searchParams, setSearchParams] = useSearchParams()
  const period = activityPeriod(searchParams.get('period'))
  // Read at each render, so the bounds follow the day the page is left open
  // through; they are the same all day, hence one query.
  const { from, to } = periodBounds(period)
  const { data, error } = useQuery(activityQuery(from, to))
  // Read without `refresh`: only the modal asks for a new measurement. It
  // follows `subscription-change` through `live.ts`, like the modal.
  const subscriptions = useQuery({
    queryKey: subscriptionKeys.list(),
    queryFn: () => fetchSubscriptions(),
  })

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

      <div className="mt-6">
        {workflows.isPending && <p className="text-neutral-500">Loading workflows…</p>}
        {workflows.isError && (
          <p className="text-red-600">Could not load the workflows in progress. Retrying…</p>
        )}
        {workflows.data && <HomeWorkflows workflows={workflows.data} />}
      </div>

      <HomeActivity
        period={period}
        onPeriod={setPeriod}
        activity={data ?? null}
        error={error === null ? null : error.message}
      />

      {data && <HomeTopProjects projects={data.top_projects} />}

      {subscriptions.data && <HomeSubscriptions rows={subscriptions.data} now={new Date()} />}
    </main>
  )
}
