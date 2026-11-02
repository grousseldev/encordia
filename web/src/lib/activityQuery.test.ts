import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Activity } from '../bindings/Activity'
import { activityQuery } from './api'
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

const FROM = '2026-10-27T22:00:00.000Z'
const TO = '2026-11-03T23:00:00.000Z'

const EMPTY: Activity = {
  cost: {
    total: { kind: 'unknown', usd: null, unknown_calls: 0 },
    in_workflow: { kind: 'unknown', usd: null, unknown_calls: 0 },
    outside: { kind: 'unknown', usd: null, unknown_calls: 0 },
  },
  sessions: { total: 0, by_source: [], in_workflow: 0, launched: 0, observed: 0 },
  top_projects: [],
  workflows: {
    launched: 0,
    done: 0,
    failed: 0,
    cancelled: 0,
    in_progress: 0,
    active_ms: 0,
    waiting: {
      gate_ms: 0,
      user_ms: 0,
      queue_ms: 0,
      stopped_ms: 0,
      other_ms: 0,
      not_recorded_ms: 0,
    },
  },
  rework: {
    cost: { kind: 'recorded', usd: 0, unknown_calls: 0 },
    step_cost: { kind: 'recorded', usd: 0, unknown_calls: 0 },
    share: null,
  },
}

/** Answers `GET /api/stats` and records the URLs. Once `hold()` is called,
 * each answer waits for `release()`, so a read can stay in flight. */
function stubFetch() {
  const urls: string[] = []
  const waiting: (() => void)[] = []
  let held = false
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      urls.push(url)
      if (held) await new Promise<void>((resolve) => waiting.push(resolve))
      return new Response(JSON.stringify(EMPTY))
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

/** The Home's Activity query, watched as the page watches it. */
function watch(from = FROM, to = TO) {
  const queryClient = new QueryClient()
  const observer = new QueryObserver(queryClient, activityQuery(from, to))
  const unsubscribe = observer.subscribe(() => {})
  return { queryClient, observer, unsubscribe }
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('the Activity query', () => {
  it('asks for the Period’s bounds, and a new Period is a new request', async () => {
    const { urls } = stubFetch()
    const queryClient = new QueryClient()
    const sevenDays = new QueryObserver(queryClient, activityQuery(FROM, TO))
    const unsubscribeSeven = sevenDays.subscribe(() => {})
    await vi.waitFor(() => expect(sevenDays.getCurrentResult().isSuccess).toBe(true))

    const thirtyDays = new QueryObserver(queryClient, activityQuery('2026-10-03T22:00:00.000Z', TO))
    const unsubscribeThirty = thirtyDays.subscribe(() => {})
    await vi.waitFor(() => expect(thirtyDays.getCurrentResult().isSuccess).toBe(true))

    expect(urls).toEqual([
      '/api/stats?from=2026-10-27T22%3A00%3A00.000Z&to=2026-11-03T23%3A00%3A00.000Z',
      '/api/stats?from=2026-10-03T22%3A00%3A00.000Z&to=2026-11-03T23%3A00%3A00.000Z',
    ])
    unsubscribeSeven()
    unsubscribeThirty()
  })

  it('is read again on a session change, a Workflow change of any project, a resync and a reconnection, never on a Terminal change', async () => {
    const { urls } = stubFetch()
    const { queryClient, observer, unsubscribe } = watch()
    await vi.waitFor(() => expect(observer.getCurrentResult().isSuccess).toBe(true))
    expect(urls.length).toBe(1)

    const events: LiveEvent[] = [
      sessionChange,
      workflowChange(12),
      workflowChange(13),
      { type: 'resync' },
      { type: 'reconnect' },
    ]
    for (const [index, event] of events.entries()) {
      invalidateForEvent(queryClient, event, null, null)
      await vi.waitFor(() => expect(urls.length).toBe(index + 2))
    }

    invalidateForEvent(queryClient, terminalChange, null, null)
    await vi.waitFor(() => expect(observer.getCurrentResult().isFetching).toBe(false))
    expect(urls.length).toBe(events.length + 1)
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

describe('the Activity key in queryKeysForEvent', () => {
  it('is touched by every event but a Terminal change, whatever page is open', () => {
    const touches = (event: LiveEvent) =>
      queryKeysForEvent(event, null, null).some((key) => key.length === 1 && key[0] === 'activity')

    expect(touches(sessionChange)).toBe(true)
    expect(touches(workflowChange(12))).toBe(true)
    expect(touches({ type: 'resync' })).toBe(true)
    expect(touches({ type: 'reconnect' })).toBe(true)
    expect(touches(terminalChange)).toBe(false)
  })
})
