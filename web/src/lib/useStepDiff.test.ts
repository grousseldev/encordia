import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { StepDiff } from '../bindings/StepDiff'
import { fetchStepDiff } from './api'
import { invalidateForEvent, type LiveEvent } from './live'
import { stepDiffQuery } from './useStepDiff'

const diff: StepDiff = {
  state: 'live',
  reason: null,
  files: [],
  additions: 0,
  deletions: 0,
  overlaps: [],
}

/** Answers every request with `diff` (or a bare status) and records the URLs. */
function stubFetch(status = 200): string[] {
  const urls: string[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      urls.push(url)
      return new Response(status === 200 ? JSON.stringify(diff) : null, { status })
    }),
  )
  return urls
}

afterEach(() => vi.unstubAllGlobals())

describe('fetchStepDiff', () => {
  it("reads a step's diff, and an item's from its own route, ids encoded", async () => {
    const urls = stubFetch()

    expect(await fetchStepDiff(5, 'implement', null)).toEqual({ found: true, diff })
    await fetchStepDiff(5, 'impl ement', 'a/b')

    expect(urls).toEqual([
      '/api/workflows/5/steps/implement/diff',
      '/api/workflows/5/steps/impl%20ement/items/a%2Fb/diff',
    ])
  })

  it('is not found for a Workflow, step or item that is gone, and fails on any other status', async () => {
    stubFetch(404)
    expect(await fetchStepDiff(5, 'implement', null)).toEqual({ found: false })

    stubFetch(500)
    await expect(fetchStepDiff(5, 'implement', null)).rejects.toThrow()
  })
})

describe('the Diff tab query', () => {
  const open = { source: 'omp', sessionId: 's1' }
  const sessionChange = (session_id: string): LiveEvent => ({
    type: 'session-change',
    change: { source: 'omp', session_id, kind: 'updated' },
  })
  const workflowChange = (workflow_id: number): LiveEvent => ({
    type: 'workflow-change',
    change: { workflow_id, project_id: 12 },
  })

  /** The diff of item `t1`, watched as the open tab watches it, once its
   * first fetch is over (`enabled`), or never started (not). */
  async function watch(enabled: boolean) {
    const urls = stubFetch()
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, stepDiffQuery(5, 'implement', 't1', enabled))
    const unsubscribe = observer.subscribe(() => {})
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))
    return { queryClient, observer, urls, unsubscribe }
  }

  it('fetches nothing while the tab is closed', async () => {
    const { urls, unsubscribe } = await watch(false)

    expect(urls).toEqual([])
    unsubscribe()
  })

  it("refetches on a session-change naming the unit's session, not another's", async () => {
    const { queryClient, observer, urls, unsubscribe } = await watch(true)
    expect(urls.length).toBe(1)

    invalidateForEvent(queryClient, sessionChange('other'), open, null, null, 5)
    expect(observer.getCurrentResult().fetchStatus).toBe('idle')

    invalidateForEvent(queryClient, sessionChange('s1'), open, null, null, 5)
    expect(observer.getCurrentResult().fetchStatus).toBe('fetching')
    await vi.waitFor(() => expect(urls.length).toBe(2))
    unsubscribe()
  })

  it("refetches on the Workflow's workflow-change, not another Workflow's", async () => {
    const { queryClient, observer, urls, unsubscribe } = await watch(true)

    invalidateForEvent(queryClient, workflowChange(6), null, null, null, 5)
    expect(observer.getCurrentResult().fetchStatus).toBe('idle')

    invalidateForEvent(queryClient, workflowChange(5), null, null, null, 5)
    expect(observer.getCurrentResult().fetchStatus).toBe('fetching')
    await vi.waitFor(() => expect(urls.length).toBe(2))
    unsubscribe()
  })

  it('refetches on a resync', async () => {
    const { queryClient, observer, unsubscribe } = await watch(true)

    invalidateForEvent(queryClient, { type: 'resync' }, null, null)

    expect(observer.getCurrentResult().fetchStatus).toBe('fetching')
    unsubscribe()
  })
})
