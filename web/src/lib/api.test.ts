import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ProjectRow } from '../bindings/ProjectRow'
import {
  declareProject,
  fetchAgentTimeline,
  fetchProjectDetail,
  fetchProjects,
  fetchSessionDetail,
  fetchSessions,
  setProjectHidden,
} from './api'
import { isUnauthorized, resetUnauthorized, UnauthorizedError } from './auth'

const project: ProjectRow = {
  id: 12,
  root: '/Users/demo/code/my-app',
  session_count: 3,
  last_activity: '2026-01-01T00:00:00Z',
  cost: { kind: 'recorded', usd: 1.5 },
  declared: false,
  hidden: false,
}

/** Replaces `fetch` with a stub answering `response` and returns it, to
 * read the request the client sent. */
function stubFetch(response: Response) {
  const stub = vi.fn().mockResolvedValue(response)
  vi.stubGlobal('fetch', stub)
  return stub
}

afterEach(() => {
  vi.unstubAllGlobals()
  resetUnauthorized()
})

describe('a 401 from any API call', () => {
  const calls: [string, () => Promise<unknown>][] = [
    ['fetchSessions', () => fetchSessions()],
    ['fetchSessionDetail', () => fetchSessionDetail('omp', 's1')],
    ['fetchAgentTimeline', () => fetchAgentTimeline('omp', 's1', 'main')],
    ['fetchProjects', () => fetchProjects()],
    ['fetchProjectDetail', () => fetchProjectDetail('12')],
    ['declareProject', () => declareProject('/Users/demo/code/my-app')],
    ['setProjectHidden', () => setProjectHidden(12, true)],
  ]

  it.each(calls)('%s rejects with UnauthorizedError and marks the app unauthorized', async (_name, call) => {
    stubFetch(new Response('missing or invalid access token', { status: 401 }))
    expect(isUnauthorized()).toBe(false)

    await expect(call()).rejects.toBeInstanceOf(UnauthorizedError)

    expect(isUnauthorized()).toBe(true)
  })
})

describe('fetchProjectDetail', () => {
  it('reads the project and its sessions', async () => {
    const stub = stubFetch(Response.json({ project, sessions: [] }))

    const result = await fetchProjectDetail('none')

    expect(stub.mock.calls[0][0]).toBe('/api/projects/none')
    expect(result).toEqual({ found: true, detail: { project, sessions: [] } })
  })

  it('reports an unknown project as not found instead of throwing', async () => {
    stubFetch(new Response('unknown project', { status: 404 }))

    expect(await fetchProjectDetail('99')).toEqual({ found: false })
  })
})

describe('declareProject', () => {
  it('posts the typed path and returns the project the server created', async () => {
    const stub = stubFetch(Response.json(project, { status: 201 }))

    const result = await declareProject('/Users/demo/code/my-app')

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects')
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({ path: '/Users/demo/code/my-app' })
    expect(result).toEqual({ ok: true, project })
  })

  it('returns the project the server already knew', async () => {
    stubFetch(Response.json(project, { status: 200 }))

    expect(await declareProject('/Users/demo/code/my-app')).toEqual({ ok: true, project })
  })

  it("returns the server's message on a 400", async () => {
    stubFetch(new Response('path must be absolute', { status: 400 }))

    expect(await declareProject('relative/dir')).toEqual({
      ok: false,
      message: 'path must be absolute',
    })
  })
})

describe('setProjectHidden', () => {
  it('patches the project with the new flag and returns its row', async () => {
    const stub = stubFetch(Response.json({ ...project, hidden: true }))

    const result = await setProjectHidden(12, true)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects/12')
    expect(init.method).toBe('PATCH')
    expect(JSON.parse(init.body)).toEqual({ hidden: true })
    expect(result).toEqual({ ...project, hidden: true })
  })
})
