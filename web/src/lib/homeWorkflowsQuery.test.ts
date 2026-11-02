import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { InProgressWorkflowRow } from '../bindings/InProgressWorkflowRow'
import { homeKeys, homeWorkflowsQuery } from './api'
import { invalidateForEvent, queryKeysForEvent, type LiveEvent } from './live'

const sessionChange: LiveEvent = {
  type: 'session-change',
  change: { source: 'omp', session_id: 's1', kind: 'updated' },
}
const workflowChange = (project_id: number): LiveEvent => ({
  type: 'workflow-change',
  change: { workflow_id: 5, project_id },
})
const terminalChange: LiveEvent = {
  type: 'terminal-change',
  change: { terminal_id: 't1', project_id: 12 },
}

/** Answers `GET /api/workflows` and records the URLs. Once `hold()` is
 * called, each answer waits for `release()`, so a read can stay in flight. */
function stubFetch() {
  const urls: string[] = []
  const waiting: (() => void)[] = []
  let held = false
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      urls.push(url)
      if (held) await new Promise<void>((resolve) => waiting.push(resolve))
      return new Response(JSON.stringify([] satisfies InProgressWorkflowRow[]))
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

/** The Home's query, watched as the page watches it. */
function watch() {
  const queryClient = new QueryClient()
  const observer = new QueryObserver(queryClient, homeWorkflowsQuery())
  const unsubscribe = observer.subscribe(() => {})
  return { queryClient, observer, unsubscribe }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('the keys of the Home\'s Workflows in progress', () => {
  it('are touched by a session-change, a workflow-change of any project, a resync and a reconnection', () => {
    const events: LiveEvent[] = [
      sessionChange,
      workflowChange(12),
      workflowChange(99),
      { type: 'resync' },
      { type: 'reconnect' },
    ]

    for (const event of events) {
      expect(queryKeysForEvent(event, null, null), event.type).toContainEqual(homeKeys.workflows())
      expect(queryKeysForEvent(event, null, '12'), event.type).toContainEqual(homeKeys.workflows())
    }
  })

  it('are never touched by a terminal-change', () => {
    expect(queryKeysForEvent(terminalChange, null, null)).not.toContainEqual(homeKeys.workflows())
    expect(queryKeysForEvent(terminalChange, null, '12', 't1', 5)).not.toContainEqual(
      homeKeys.workflows(),
    )
  })
})

describe('the Home\'s Workflows in progress query', () => {
  it('asks for the running, waiting and stopped Workflows', async () => {
    const { urls } = stubFetch()
    const { observer, unsubscribe } = watch()

    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))

    expect(urls).toEqual(['/api/workflows?status=running,waiting,stopped'])
    unsubscribe()
  })

  it('refetches on a session-change, a workflow-change of any project and a resync, not on a terminal-change', async () => {
    const { urls } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))

    invalidateForEvent(queryClient, sessionChange, null, null)
    await vi.waitFor(() => expect(urls.length).toBe(2))
    invalidateForEvent(queryClient, workflowChange(99), null, null)
    await vi.waitFor(() => expect(urls.length).toBe(3))
    invalidateForEvent(queryClient, { type: 'resync' }, null, null)
    await vi.waitFor(() => expect(urls.length).toBe(4))
    invalidateForEvent(queryClient, terminalChange, null, null)

    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(4)
    unsubscribe()
  })

  it('does not cancel a read in flight, and reads once more after it when events came during it', async () => {
    const { urls, hold, release } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    hold()
    invalidateForEvent(queryClient, sessionChange, null, null)
    await vi.waitFor(() => expect(urls.length).toBe(2))

    for (let i = 0; i < 5; i++) invalidateForEvent(queryClient, workflowChange(12), null, null)
    release()
    await vi.waitFor(() => expect(urls.length).toBe(3))
    release()

    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(3)
    unsubscribe()
  })
})
