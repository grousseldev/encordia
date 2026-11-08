import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ProjectRow } from '../bindings/ProjectRow'
import { subscriptionRow, triggerDetail, triggerRow } from '../test-data'
import {
  cancelWorkflow,
  decideGate,
  declareProject,
  fetchAgentTimeline,
  fetchProjectDetail,
  fetchProjects,
  fetchRepository,
  fetchSessionDetail,
  fetchSessions,
  fetchStartPoints,
  fetchTerminals,
  fetchWorkflow,
  fetchWorkflows,
  armTrigger,
  disarmTrigger,
  fetchTriggerDetail,
  fetchTriggers,
  launchTerminal,
  launchWorkflow,
  markStepDone,
  removeWorktree,
  reopenStepTerminal,
  resumeTerminal,
  resumeWorkflow,
  retryStep,
  fetchSubscriptions,
  setProjectHidden,
  setSourceTracked,
  stopWorkflow,
  takeOverStep,
} from './api'
import { isUnauthorized, resetUnauthorized, UnauthorizedError } from './auth'

const project: ProjectRow = {
  id: 12,
  root: '/Users/demo/code/my-app',
  session_count: 3,
  last_activity: '2026-01-01T00:00:00Z',
  cost: { kind: 'recorded', usd: 1.5, unknown_calls: 0 },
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
    ['fetchSubscriptions', () => fetchSubscriptions()],
    ['setSourceTracked', () => setSourceTracked('opencode', true)],
    ['fetchTerminals', () => fetchTerminals(12)],
    ['launchTerminal', () => launchTerminal({ project_id: 12, cwd: '/x', source: 'omp' })],
    ['resumeTerminal', () => resumeTerminal({ source: 'omp', sessionId: 's1' })],
    ['fetchWorkflows', () => fetchWorkflows(12)],
    ['fetchWorkflow', () => fetchWorkflow(7)],
    ['launchWorkflow', () => launchWorkflow({ projectId: 12, template: 'feature', cwd: '/x' })],
    ['stopWorkflow', () => stopWorkflow(7)],
    ['resumeWorkflow', () => resumeWorkflow(7)],
    ['retryStep', () => retryStep({ workflowId: 7, stepId: 'spec', itemId: null })],
  ]

  it.each(calls)(
    '%s rejects with UnauthorizedError and marks the app unauthorized',
    async (_name, call) => {
      stubFetch(new Response('missing or invalid access token', { status: 401 }))
      expect(isUnauthorized()).toBe(false)

      await expect(call()).rejects.toBeInstanceOf(UnauthorizedError)

      expect(isUnauthorized()).toBe(true)
    },
  )
})

describe('fetchSubscriptions', () => {
  it('reads GET /api/subscriptions', async () => {
    const rows = [subscriptionRow()]
    const stub = stubFetch(Response.json(rows))

    expect(await fetchSubscriptions()).toEqual(rows)
    expect(stub).toHaveBeenCalledWith('/api/subscriptions', undefined)
  })

  it('asks the server to measure again with ?refresh=1', async () => {
    const stub = stubFetch(Response.json([]))

    await fetchSubscriptions(true)

    expect(stub).toHaveBeenCalledWith('/api/subscriptions?refresh=1', undefined)
  })

  it('rejects on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(fetchSubscriptions()).rejects.toThrow('500')
  })
})

describe('setSourceTracked', () => {
  it('sends PUT /api/subscriptions/{source} with {tracked} and returns the row', async () => {
    const row = subscriptionRow({ source: 'opencode', channel: 'token' })
    const stub = stubFetch(Response.json(row))

    expect(await setSourceTracked('opencode', true)).toEqual(row)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/subscriptions/opencode')
    expect(init.method).toBe('PUT')
    expect(init.headers).toEqual({ 'content-type': 'application/json' })
    expect(JSON.parse(init.body)).toEqual({ tracked: true })
  })

  it('rejects when the server refuses', async () => {
    stubFetch(new Response('unknown source', { status: 404 }))

    await expect(setSourceTracked('oh-my-pi', true)).rejects.toThrow('404')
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

describe('fetchRepository', () => {
  it('rejects with the route error and the message the server gave', async () => {
    stubFetch(new Response('internal server error', { status: 500 }))

    await expect(fetchRepository(12)).rejects.toThrow(
      'GET /api/projects/12/repository failed: 500 (internal server error)',
    )
  })
})

describe('fetchStartPoints', () => {
  it('reads the start points of the project from its route', async () => {
    const points = [
      { ref: 'origin/main', commit: 'a'.repeat(40), clean: true, reason: null },
      { ref: 'feat-x', commit: 'b'.repeat(40), clean: false, reason: 'no upstream' },
    ]
    const stub = stubFetch(Response.json(points))

    expect(await fetchStartPoints(12)).toEqual(points)
    expect(stub.mock.calls[0][0]).toBe('/api/projects/12/start-points')
  })

  it('rejects with the route error and the message git gave', async () => {
    stubFetch(new Response('git timed out after 5 s', { status: 500 }))

    await expect(fetchStartPoints(12)).rejects.toThrow(
      'GET /api/projects/12/start-points failed: 500 (git timed out after 5 s)',
    )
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

    expect(await declareProject('/Users/demo/code/my-app')).toEqual({
      ok: true,
      project,
    })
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

describe('fetchTerminals', () => {
  it("reads one project's Terminals", async () => {
    const stub = stubFetch(Response.json([]))

    const result = await fetchTerminals(12)

    expect(stub.mock.calls[0][0]).toBe('/api/terminals?project_id=12')
    expect(result).toEqual([])
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(fetchTerminals(12)).rejects.toThrow('500')
  })
})

describe('launchTerminal', () => {
  const request = {
    project_id: 12,
    cwd: '/Users/demo/code/my-app',
    source: 'claude-code' as const,
    model: 'opus[1m]',
    name: 'spike',
  }

  it("posts the launch and returns the new Terminal's id", async () => {
    const stub = stubFetch(Response.json({ terminal_id: 'abc' }, { status: 201 }))

    const result = await launchTerminal(request)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/terminals')
    expect(init.method).toBe('POST')
    expect(init.headers['content-type']).toBe('application/json')
    expect(JSON.parse(init.body)).toEqual(request)
    expect(result).toEqual({ ok: true, terminalId: 'abc' })
  })

  it.each([400, 409, 422])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('invalid model', { status }))

    expect(await launchTerminal(request)).toEqual({
      ok: false,
      message: 'invalid model',
    })
  })

  it('posts a new Session worktree request in place of a cwd', async () => {
    const stub = stubFetch(Response.json({ terminal_id: 'abc', cwd: '/x' }, { status: 201 }))
    const worktreeRequest = {
      project_id: 12,
      source: 'omp' as const,
      new_worktree: { name: 'fix-login' },
    }

    expect(await launchTerminal(worktreeRequest)).toEqual({ ok: true, terminalId: 'abc' })
    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual(worktreeRequest)
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(launchTerminal(request)).rejects.toThrow('500')
  })
})

describe('resumeTerminal', () => {
  it("posts the resume and returns the Terminal's id, new or already running", async () => {
    const stub = stubFetch(Response.json({ terminal_id: 'abc' }, { status: 200 }))

    const result = await resumeTerminal({
      source: 'claude-code',
      sessionId: 's 1',
      model: 'opus[1m]',
      name: 'spike',
    })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/terminals')
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({
      resume: { source: 'claude-code', session_id: 's 1' },
      model: 'opus[1m]',
      name: 'spike',
    })
    expect(result).toEqual({ ok: true, terminalId: 'abc' })
  })

  it('leaves out the model and the name when there are none', async () => {
    const stub = stubFetch(Response.json({ terminal_id: 'abc' }, { status: 201 }))

    await resumeTerminal({ source: 'omp', sessionId: 's1' })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({
      resume: { source: 'omp', session_id: 's1' },
    })
  })

  it.each([400, 404, 409, 422])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('no working directory', { status }))

    expect(await resumeTerminal({ source: 'omp', sessionId: 's1' })).toEqual({
      ok: false,
      message: 'no working directory',
    })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(resumeTerminal({ source: 'omp', sessionId: 's1' })).rejects.toThrow('500')
  })
})

describe('launchWorkflow', () => {
  const request = {
    projectId: 12,
    template: 'feature',
    cwd: '/Users/demo/code/my-app',
    name: 'Release 1.2',
  }

  it("posts the launch to the project's Workflows and returns the new Workflow's id", async () => {
    const stub = stubFetch(Response.json({ id: 7 }, { status: 201 }))

    const result = await launchWorkflow(request)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects/12/workflows')
    expect(init.method).toBe('POST')
    expect(init.headers['content-type']).toBe('application/json')
    expect(JSON.parse(init.body)).toEqual({
      template: 'feature',
      cwd: '/Users/demo/code/my-app',
      name: 'Release 1.2',
    })
    expect(result).toEqual({ ok: true, workflowId: 7 })
  })

  it('leaves the name out when there is none, so the server generates it', async () => {
    const stub = stubFetch(Response.json({ id: 7 }, { status: 201 }))

    await launchWorkflow({ projectId: 12, template: 'feature', cwd: '/x' })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({ template: 'feature', cwd: '/x' })
  })

  it('sends the step inputs, step id to text, when the form collected some', async () => {
    const stub = stubFetch(Response.json({ id: 7 }, { status: 201 }))

    await launchWorkflow({
      projectId: 12,
      template: 'feature',
      cwd: '/x',
      inputs: { grill: 'Add dark mode\n  to the settings', spec: '' },
    })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({
      template: 'feature',
      cwd: '/x',
      inputs: { grill: 'Add dark mode\n  to the settings', spec: '' },
    })
  })

  it('sends the Workflow inputs as `workflow_inputs`, next to the step inputs', async () => {
    const stub = stubFetch(Response.json({ id: 7 }, { status: 201 }))

    await launchWorkflow({
      projectId: 12,
      template: 'feature',
      cwd: '/x',
      workflowInputs: { branch: 'main', idea: 'dark\nmode' },
      inputs: { grill: 'x' },
    })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({
      template: 'feature',
      cwd: '/x',
      workflow_inputs: { branch: 'main', idea: 'dark\nmode' },
      inputs: { grill: 'x' },
    })
  })

  it('sends `new_worktree: {from}` and no `cwd` for a new Workflow worktree, and returns the id', async () => {
    const stub = stubFetch(Response.json({ id: 7, cwd: '/data/workflow-worktrees/12/x' }, { status: 201 }))

    const result = await launchWorkflow({
      projectId: 12,
      template: 'feature',
      newWorktree: { from: 'origin/main' },
    })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({
      template: 'feature',
      new_worktree: { from: 'origin/main' },
    })
    expect(result).toEqual({ ok: true, workflowId: 7 })
  })

  it.each([400, 404, 409, 422])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('template "feature" is invalid\n  line 4: bad key', { status }))

    expect(await launchWorkflow(request)).toEqual({
      ok: false,
      message: 'template "feature" is invalid\n  line 4: bad key',
    })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(launchWorkflow(request)).rejects.toThrow('500')
  })
})

describe('stopWorkflow', () => {
  it('posts the stop and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await stopWorkflow(7)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/workflows/7/stop')
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true })
  })

  it.each([404, 409])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('the workflow is not running', { status }))

    expect(await stopWorkflow(7)).toEqual({ ok: false, message: 'the workflow is not running' })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(stopWorkflow(7)).rejects.toThrow('500')
  })
})

describe('cancelWorkflow', () => {
  it('posts the cancel and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await cancelWorkflow(7)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/workflows/7/cancel')
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true })
  })

  it.each([404, 409])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('the workflow is done', { status }))

    expect(await cancelWorkflow(7)).toEqual({ ok: false, message: 'the workflow is done' })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(cancelWorkflow(7)).rejects.toThrow('500')
  })
})

describe('removeWorktree', () => {
  it('posts the path and force to the project and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await removeWorktree(12, '/Users/demo/code/my-app-alpha', false)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects/12/worktrees/remove')
    expect(init.method).toBe('POST')
    expect(init.headers).toEqual({ 'content-type': 'application/json' })
    expect(JSON.parse(init.body)).toEqual({ path: '/Users/demo/code/my-app-alpha', force: false })
    expect(result).toEqual({ ok: true })
  })

  it.each([400, 404, 422, 500])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('git said no', { status }))

    expect(await removeWorktree(12, '/code/alpha', false)).toEqual({
      ok: false,
      message: 'git said no',
    })
  })

  it('returns the refusal the server explains in JSON on a 409', async () => {
    const refusal = {
      kind: 'blocked',
      blockers: [
        { kind: 'terminal', terminal_id: 't-1' },
        { kind: 'locked', reason: null },
      ],
    }
    stubFetch(
      new Response(JSON.stringify(refusal), {
        status: 409,
        headers: { 'content-type': 'application/json' },
      }),
    )

    expect(await removeWorktree(12, '/code/alpha', false)).toEqual({ ok: false, refusal })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('teapot', { status: 418 }))

    await expect(removeWorktree(12, '/code/alpha', false)).rejects.toThrow('418')
  })
})

describe('resumeWorkflow', () => {
  it('posts the resume and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await resumeWorkflow(7)

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/workflows/7/resume')
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true })
  })

  it.each([404, 409, 422])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('the directory is gone', { status }))

    expect(await resumeWorkflow(7)).toEqual({ ok: false, message: 'the directory is gone' })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(resumeWorkflow(7)).rejects.toThrow('500')
  })
})

describe('retryStep', () => {
  it('posts the retry of the step and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await retryStep({ workflowId: 7, stepId: 'spec/1', itemId: null })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/workflows/7/steps/spec%2F1/retry')
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true })
  })

  it.each([404, 409, 422])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('resume the workflow first', { status }))

    expect(await retryStep({ workflowId: 7, stepId: 'spec', itemId: null })).toEqual({
      ok: false,
      message: 'resume the workflow first',
    })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(retryStep({ workflowId: 7, stepId: 'spec', itemId: null })).rejects.toThrow('500')
  })
})

describe('fetchWorkflows', () => {
  it("reads one project's Workflows", async () => {
    const stub = stubFetch(Response.json([{ id: 7, name: 'a' }]))

    expect(await fetchWorkflows(12)).toEqual([{ id: 7, name: 'a' }])
    expect(stub.mock.calls[0][0]).toBe('/api/projects/12/workflows')
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(fetchWorkflows(12)).rejects.toThrow('500')
  })
})

describe('fetchWorkflow', () => {
  it('reads the Workflow', async () => {
    const stub = stubFetch(Response.json({ id: 7, name: 'a', steps: [] }))

    expect(await fetchWorkflow(7)).toEqual({ found: true, workflow: { id: 7, name: 'a', steps: [] } })
    expect(stub.mock.calls[0][0]).toBe('/api/workflows/7')
  })

  it('reports an unknown Workflow as not found instead of throwing', async () => {
    stubFetch(new Response('unknown workflow', { status: 404 }))

    expect(await fetchWorkflow(7)).toEqual({ found: false })
  })
})

describe('markStepDone', () => {
  it('posts the end of the step and reports it done on a 204', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    const result = await markStepDone({ workflowId: 7, stepId: 'spec/1', itemId: null })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/workflows/7/steps/spec%2F1/done')
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true })
  })

  it.each([404, 409])("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('the session has no reply yet', { status }))

    expect(await markStepDone({ workflowId: 7, stepId: 'spec', itemId: null })).toEqual({
      ok: false,
      message: 'the session has no reply yet',
    })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(markStepDone({ workflowId: 7, stepId: 'spec', itemId: null })).rejects.toThrow('500')
  })
})

describe.each([
  ['reopenStepTerminal', reopenStepTerminal, 'reopen', [200, 201], [404, 409, 422]],
  ['takeOverStep', takeOverStep, 'takeover', [201], [404, 409, 422]],
] as const)('%s', (_name, call, action, opened, refused) => {
  it.each(opened)('posts the %i and gives the Terminal the step now has', async (status) => {
    const stub = stubFetch(
      new Response(JSON.stringify({ terminal_id: 't9' }), {
        status,
        headers: { 'content-type': 'application/json' },
      }),
    )

    const result = await call({ workflowId: 7, stepId: 'spec/1', itemId: null })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe(`/api/workflows/7/steps/spec%2F1/${action}`)
    expect(init.method).toBe('POST')
    expect(result).toEqual({ ok: true, terminalId: 't9' })
  })

  it.each(refused)("returns the server's message on a %i", async (status) => {
    stubFetch(new Response('the step is not waiting for the user', { status }))

    expect(await call({ workflowId: 7, stepId: 'spec', itemId: null })).toEqual({
      ok: false,
      message: 'the step is not waiting for the user',
    })
  })

  it('fails on any other status', async () => {
    stubFetch(new Response('boom', { status: 500 }))

    await expect(call({ workflowId: 7, stepId: 'spec', itemId: null })).rejects.toThrow('500')
  })
})

describe('an action on an item of a repeated step', () => {
  const item = { workflowId: 7, stepId: 'implement', itemId: 't/1' }
  const base = '/api/workflows/7/steps/implement/items/t%2F1'

  it('posts the gate decision to the item route', async () => {
    const approve = stubFetch(new Response(null, { status: 204 }))
    expect(await decideGate({ ...item, comment: null })).toEqual({ ok: true })
    expect(approve.mock.calls[0][0]).toBe(`${base}/approve`)

    const refuse = stubFetch(new Response(null, { status: 204 }))
    await decideGate({ ...item, comment: 'Add a test.' })
    expect(refuse.mock.calls[0][0]).toBe(`${base}/refuse`)
    expect(refuse.mock.calls[0][1].body).toBe('{"comment":"Add a test."}')
  })

  it.each([
    ['Step done', markStepDone, 'done', new Response(null, { status: 204 })],
    ['Retry', retryStep, 'retry', new Response(null, { status: 204 })],
  ] as const)('posts %s to the item route', async (_name, call, action, response) => {
    const stub = stubFetch(response)

    expect(await call(item)).toEqual({ ok: true })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe(`${base}/${action}`)
    expect(init.method).toBe('POST')
  })

  it.each([
    ['Reopen terminal', reopenStepTerminal, 'reopen'],
    ['Take over', takeOverStep, 'takeover'],
  ] as const)('posts %s to the item route', async (_name, call, action) => {
    const stub = stubFetch(
      new Response(JSON.stringify({ terminal_id: 't9' }), {
        status: 201,
        headers: { 'content-type': 'application/json' },
      }),
    )

    expect(await call(item)).toEqual({ ok: true, terminalId: 't9' })

    expect(stub.mock.calls[0][0]).toBe(`${base}/${action}`)
  })

  it("returns the server's message when the item route refuses", async () => {
    stubFetch(new Response('worktree is gone', { status: 422 }))
    expect(await takeOverStep(item)).toEqual({ ok: false, message: 'worktree is gone' })

    stubFetch(new Response('directory /w/t1 does not exist', { status: 422 }))
    expect(await decideGate({ ...item, comment: 'Fix it.' })).toEqual({
      ok: false,
      message: 'directory /w/t1 does not exist',
    })
  })

  it('keeps the step route for a step that does not repeat', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    await markStepDone({ workflowId: 7, stepId: 'spec', itemId: null })

    expect(stub.mock.calls[0][0]).toBe('/api/workflows/7/steps/spec/done')
  })
})

describe('the trigger routes', () => {
  it('fetchTriggers reads the project\'s trigger list', async () => {
    const stub = stubFetch(Response.json([triggerRow()]))

    expect(await fetchTriggers(12)).toEqual([triggerRow()])
    expect(stub).toHaveBeenCalledWith('/api/projects/12/triggers', undefined)
  })

  it('fetchTriggerDetail reads one trigger, and is null for a name the project lacks', async () => {
    const stub = stubFetch(Response.json(triggerDetail()))
    expect(await fetchTriggerDetail(12, 'nightly')).toEqual(triggerDetail())
    expect(stub).toHaveBeenCalledWith('/api/projects/12/triggers/nightly', undefined)

    stubFetch(new Response('unknown trigger', { status: 404 }))
    expect(await fetchTriggerDetail(12, 'gone')).toBeNull()
  })

  it('armTrigger posts the fingerprint and the place, and returns the new detail', async () => {
    const armed = triggerDetail({ state: 'armed' })
    const stub = stubFetch(Response.json(armed))

    const result = await armTrigger({
      projectId: 12,
      name: 'nightly',
      fingerprint: '0a1b2c3d4e5f6071',
      place: { newWorktree: { from: 'origin/main' } },
    })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects/12/triggers/nightly/arm')
    expect(init.method).toBe('POST')
    expect(init.headers['content-type']).toBe('application/json')
    expect(JSON.parse(init.body)).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      new_worktree: { from: 'origin/main' },
    })
    expect(result).toEqual({ ok: true, detail: armed })
  })

  it('armTrigger sends include_current when the dialog asked for it', async () => {
    const stub = stubFetch(Response.json(triggerDetail({ state: 'armed' })))

    await armTrigger({
      projectId: 12,
      name: 'prs-behind',
      fingerprint: '0a1b2c3d4e5f6071',
      place: { cwd: '/x' },
      includeCurrent: true,
    })

    expect(JSON.parse(stub.mock.calls[0][1].body)).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      cwd: '/x',
      include_current: true,
    })
  })

  it('armTrigger shows a 409 as a stale-files message, and a 422 as the server wrote it', async () => {
    stubFetch(new Response('the files of trigger "nightly" changed since you read them', { status: 409 }))
    const stale = await armTrigger({
      projectId: 12,
      name: 'nightly',
      fingerprint: 'old',
      place: { cwd: '/x' },
    })
    expect(stale).toMatchObject({ ok: false, stale: true })
    expect(stale.ok === false && stale.message).toContain('changed since you read them')

    stubFetch(new Response('trigger "nightly" is invalid', { status: 422 }))
    const invalid = await armTrigger({
      projectId: 12,
      name: 'nightly',
      fingerprint: 'old',
      place: { cwd: '/x' },
    })
    expect(invalid).toEqual({ ok: false, stale: false, message: 'trigger "nightly" is invalid' })
  })

  it('disarmTrigger posts to the disarm route', async () => {
    const stub = stubFetch(new Response(null, { status: 204 }))

    await disarmTrigger({ projectId: 12, name: 'nightly' })

    const [url, init] = stub.mock.calls[0]
    expect(url).toBe('/api/projects/12/triggers/nightly/disarm')
    expect(init.method).toBe('POST')
  })
})
