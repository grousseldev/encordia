import { focusManager, QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import { repositoryStatus } from '../test-data'
import { repositoryQuery } from './api'
import { invalidateForEvent, type LiveEvent } from './live'

const sessionChange: LiveEvent = {
  type: 'session-change',
  change: { source: 'omp', session_id: 's1', kind: 'updated' },
}

/** Answers `GET /api/projects/{id}/repository` and records the URLs. Once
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
      return new Response(JSON.stringify([repositoryStatus()] satisfies RepositoryStatus[]))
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

/** The open project page's Repository query, watched as the page watches it. */
function watch() {
  const queryClient = new QueryClient()
  // What `QueryClientProvider` does: subscribes the client to window focus.
  queryClient.mount()
  const observer = new QueryObserver(queryClient, repositoryQuery(12))
  const unsubscribe = observer.subscribe(() => {})
  return { queryClient, observer, unsubscribe }
}

afterEach(() => {
  vi.unstubAllGlobals()
  focusManager.setFocused(undefined)
})

describe('the Repository query', () => {
  it('refetches when the browser window gets the focus back', async () => {
    const { urls } = stubFetch()
    const { observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    expect(urls).toEqual(['/api/projects/12/repository'])

    focusManager.setFocused(false)
    focusManager.setFocused(true)

    await vi.waitFor(() => expect(urls.length).toBe(2))
    unsubscribe()
  })

  it('refetches on a session-change of the open project page', async () => {
    const { urls } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))

    invalidateForEvent(queryClient, sessionChange, null, '12')

    await vi.waitFor(() => expect(urls.length).toBe(2))
    unsubscribe()
  })

  it('does not cancel a read in flight, and reads once more after it when events came during it', async () => {
    const { urls, hold, release } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    hold()
    invalidateForEvent(queryClient, sessionChange, null, '12')
    await vi.waitFor(() => expect(urls.length).toBe(2))

    for (let i = 0; i < 5; i++) invalidateForEvent(queryClient, sessionChange, null, '12')
    release()
    // The read in flight may have run git before the events' changes: one
    // more read follows it, whatever the number of events.
    await vi.waitFor(() => expect(urls.length).toBe(3))
    release()

    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(3)
    unsubscribe()
  })
})
