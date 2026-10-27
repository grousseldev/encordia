import { focusManager, QueryClient, QueryObserver } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { directoryDiff } from '../test-data'
import { fetchDirectoryDiff } from './api'
import { directoryDiffQuery } from './useDirectoryDiff'

const diff = directoryDiff()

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

describe('fetchDirectoryDiff', () => {
  it("reads a session's Directory diff from its route, Source and id encoded", async () => {
    const urls = stubFetch()

    expect(await fetchDirectoryDiff('omp', 's1', 'branch')).toEqual({ found: true, diff })
    await fetchDirectoryDiff('claude code', 'a/b', 'head')

    expect(urls).toEqual([
      '/api/sessions/omp/s1/diff?base=branch',
      '/api/sessions/claude%20code/a%2Fb/diff?base=head',
    ])
  })

  it('is not found for a session that is gone, and fails on any other status', async () => {
    stubFetch(404)
    expect(await fetchDirectoryDiff('omp', 's1', 'branch')).toEqual({ found: false })

    stubFetch(500)
    await expect(fetchDirectoryDiff('omp', 's1', 'branch')).rejects.toThrow()
  })
})

describe('the Directory diff query', () => {
  async function watch(enabled: boolean) {
    const urls = stubFetch()
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, directoryDiffQuery('omp', 's1', 'branch', enabled))
    const unsubscribe = observer.subscribe(() => {})
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))
    return { urls, unsubscribe }
  }

  it('fetches nothing while the tab is not displayed', async () => {
    const { urls, unsubscribe } = await watch(false)

    expect(urls).toEqual([])
    unsubscribe()
  })

  it('fetches once while the tab is displayed', async () => {
    const { urls, unsubscribe } = await watch(true)

    expect(urls).toEqual(['/api/sessions/omp/s1/diff?base=branch'])
    unsubscribe()
  })
})

describe('the Directory diff query, base and refetch', () => {
  /** Answers each request once `release()` is called, recording the URLs. */
  function stubSlowFetch() {
    const urls: string[] = []
    const pending: (() => void)[] = []
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) => {
        urls.push(url)
        await new Promise<void>((resolve) => pending.push(resolve))
        return new Response(JSON.stringify(diff), { status: 200 })
      }),
    )
    return { urls, release: () => pending.splice(0).forEach((resolve) => resolve()) }
  }

  it('reads each base from its own query, the other base being asked only when chosen', async () => {
    const urls = stubFetch()
    const queryClient = new QueryClient()
    const branch = new QueryObserver(queryClient, directoryDiffQuery('omp', 's1', 'branch', true))
    const unsubscribeBranch = branch.subscribe(() => {})
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))
    expect(urls).toEqual(['/api/sessions/omp/s1/diff?base=branch'])

    const head = new QueryObserver(queryClient, directoryDiffQuery('omp', 's1', 'head', true))
    const unsubscribeHead = head.subscribe(() => {})
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))

    expect(urls).toEqual([
      '/api/sessions/omp/s1/diff?base=branch',
      '/api/sessions/omp/s1/diff?base=head',
    ])
    unsubscribeBranch()
    unsubscribeHead()
  })

  it('reads again when the window gets the focus back, once, and not while a read is in flight', async () => {
    const { urls, release } = stubSlowFetch()
    const queryClient = new QueryClient()
    queryClient.mount()
    const observer = new QueryObserver(queryClient, directoryDiffQuery('omp', 's1', 'branch', true))
    const unsubscribe = observer.subscribe(() => {})
    await vi.waitFor(() => expect(urls).toHaveLength(1))
    release()
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))

    focusManager.setFocused(false)
    focusManager.setFocused(true)
    await vi.waitFor(() => expect(urls).toHaveLength(2))
    // The read is still in flight: another focus neither cancels nor doubles it.
    focusManager.setFocused(false)
    focusManager.setFocused(true)
    release()
    await vi.waitFor(() => expect(queryClient.isFetching()).toBe(0))

    expect(urls).toHaveLength(2)
    unsubscribe()
    queryClient.unmount()
    focusManager.setFocused(undefined)
  })
})
