// The `/` route (spec #344, milestone 4a): the Home, the page that covers
// every project. Its "Workflows in progress" block (ticket #347) is read only
// and follows `live.ts`'s events. Its Activity (ticket #348) is the figures of
// a Period of 7 or 30 days, kept in the URL as `?period=30d`; the browser gives
// the server the Period's bounds in its time zone and the server does every
// sum. Its "Top projects by cost" (ticket #350) come in the same answer. Its
// "Subscriptions" block (milestone 4c, ticket #359) comes after them, so
// nothing of 4a moves. Its "Upcoming triggers" block (spec #433)
// comes right after the Workflows in progress: it reads the Triggers of every
// project that is not hidden under the project page's own keys, so `live.ts`
// keeps it fresh without a change. Its "Triggers needing review" block
// (issue #443) comes right before it, from the same Trigger reads.

import { useQueries, useQuery } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { HomeActivity } from '../components/HomeActivity'
import { HomeReviewTriggers } from '../components/HomeReviewTriggers'
import { HomeSubscriptions } from '../components/HomeSubscriptions'
import { HomeTopProjects } from '../components/HomeTopProjects'
import { HomeUpcomingTriggers } from '../components/HomeUpcomingTriggers'
import { HomeWorkflows } from '../components/HomeWorkflows'
import { activityPeriod, periodBounds, type ActivityPeriod } from '../lib/activityPeriod'
import {
  activityQuery,
  fetchProjects,
  fetchSubscriptions,
  fetchTriggerPause,
  fetchTriggers,
  homeWorkflowsQuery,
  projectKeys,
  subscriptionKeys,
  triggerKeys,
} from '../lib/api'
import { triggersNeedingReview } from '../lib/triggersNeedingReview'
import {
  awaitingFirstReads,
  failedReads,
  readFailed,
  triggerProjects,
  upcomingTriggers,
} from '../lib/upcomingTriggers'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function HomePage() {
  useDocumentTitle(['Home'])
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

  // The Triggers of every project that is not hidden, one query each, under
  // the keys of the project page; and the global Trigger pause.
  const projects = useQuery({ queryKey: projectKeys.list(), queryFn: fetchProjects })
  const triggerList = triggerProjects(projects.data ?? [])
  const triggerReads = useQueries({
    queries: triggerList.map((project) => ({
      queryKey: triggerKeys.list(project.id),
      queryFn: () => fetchTriggers(project.id),
    })),
  })
  const triggerPause = useQuery({ queryKey: triggerKeys.pause(), queryFn: fetchTriggerPause })
  const readLists = triggerList.flatMap((project, index) => {
    const triggers = triggerReads[index].data
    return triggers === undefined ? [] : [{ project, triggers }]
  })
  const upcoming = upcomingTriggers(readLists)
  const needingReview = triggersNeedingReview(readLists)
  const failedProjects = failedReads(triggerReads)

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
    <main className="mx-auto max-w-7xl p-8">
      <h1 className="font-display text-2xl font-semibold">Home</h1>

      <div className="mt-6">
        {workflows.isPending && <p className="text-muted">Loading workflows…</p>}
        {workflows.isError && (
          <p className="text-error">Could not load the workflows in progress. Retrying…</p>
        )}
        {workflows.data && <HomeWorkflows workflows={workflows.data} />}
      </div>

      {projects.data === undefined ? (
        <p className={`mt-6 ${projects.isError ? 'text-error' : 'text-muted'}`}>
          {projects.isError
            ? 'Could not load the projects, nor their upcoming triggers. Retrying…'
            : 'Loading upcoming triggers…'}
        </p>
      ) : awaitingFirstReads(triggerReads) ? (
        <p className="mt-6 text-muted">Loading upcoming triggers…</p>
      ) : (
        <>
          <HomeReviewTriggers rows={needingReview} />
          <HomeUpcomingTriggers
            rows={upcoming}
            pause={triggerPause.data ?? null}
            pauseFailed={readFailed(triggerPause)}
            failedProjects={failedProjects}
            now={new Date()}
          />
        </>
      )}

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
