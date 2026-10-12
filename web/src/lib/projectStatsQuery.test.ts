import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ProjectStats } from '../bindings/ProjectStats'
import { projectStatsQuery } from './api'
import { invalidateForEvent, type LiveEvent } from './live'

const sessionChange: LiveEvent = {
  type: 'session-change',
  change: { source: 'omp', session_id: 's1', kind: 'updated' },
}
const workflowChange = (project_id: number): LiveEvent => ({
  type: 'workflow-change',
  change: { workflow_id: 5, project_id },
})

/** Answers `GET /api/projects/{id}/stats` and records the URLs. Once
 * `hold()` is called, each answer waits for `release()`, so a read can stay
 * in flight. */
function stubFetch() {
  const urls: string[] = []
  const waiting: (() => void)[] = []
  let held = false
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      urls.push(url)
      if (held) await new Promise<void>((resolve) => waiting.push(resolve))
      return new Response(JSON.stringify({ cost_points: [], time_points: [], templates: [] } satisfies ProjectStats))
    }),
  )
  return {
    urls,
    hold: () => {
      held = true
    },
    release: () => {
      while (waiting.length > 0) waiting.shift()?.()
    },
  }
}

/** The open Stats tab's query, watched as the page watches it. */
function watch() {
  const queryClient = new QueryClient()
  const observer = new QueryObserver(queryClient, projectStatsQuery(12))
  const unsubscribe = observer.subscribe(() => {})
  return { queryClient, observer, unsubscribe }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('the project Stats query', () => {
  it('refetches on a session-change and on a workflow-change of the open project, not of another', async () => {
    const { urls } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    expect(urls).toEqual(['/api/projects/12/stats'])

    invalidateForEvent(queryClient, sessionChange, null, '12')
    await vi.waitFor(() => expect(urls.length).toBe(2))
    invalidateForEvent(queryClient, workflowChange(12), null, '12')
    await vi.waitFor(() => expect(urls.length).toBe(3))
    invalidateForEvent(queryClient, workflowChange(13), null, '12')

    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(3)
    unsubscribe()
  })

  it('does not cancel a read in flight, and reads once more after it when events came during it', async () => {
    const { urls, hold, release } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    hold()
    invalidateForEvent(queryClient, sessionChange, null, '12')
    await vi.waitFor(() => expect(urls.length).toBe(2))

    for (let i = 0; i < 5; i++) invalidateForEvent(queryClient, workflowChange(12), null, '12')
    release()
    await vi.waitFor(() => expect(urls.length).toBe(3))
    release()

    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(3)
    unsubscribe()
  })
})
