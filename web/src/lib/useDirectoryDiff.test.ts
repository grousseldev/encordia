import { QueryClient, QueryObserver } from '@tanstack/react-query'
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

    expect(await fetchDirectoryDiff('omp', 's1')).toEqual({ found: true, diff })
    await fetchDirectoryDiff('claude code', 'a/b')

    expect(urls).toEqual(['/api/sessions/omp/s1/diff', '/api/sessions/claude%20code/a%2Fb/diff'])
  })

  it('is not found for a session that is gone, and fails on any other status', async () => {
    stubFetch(404)
    expect(await fetchDirectoryDiff('omp', 's1')).toEqual({ found: false })

    stubFetch(500)
    await expect(fetchDirectoryDiff('omp', 's1')).rejects.toThrow()
  })
})

describe('the Directory diff query', () => {
  async function watch(enabled: boolean) {
    const urls = stubFetch()
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, directoryDiffQuery('omp', 's1', enabled))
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

    expect(urls).toEqual(['/api/sessions/omp/s1/diff'])
    unsubscribe()
  })
})
