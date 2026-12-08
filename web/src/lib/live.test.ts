import { QueryClient, QueryObserver } from '@tanstack/react-query'
import { describe, expect, it } from 'vitest'
import type { SessionChange } from '../bindings/SessionChange'
import type { SubscriptionChange } from '../bindings/SubscriptionChange'
import type { TerminalChange } from '../bindings/TerminalChange'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { TriggerChange } from '../bindings/TriggerChange'
import type { WorkflowChange } from '../bindings/WorkflowChange'
import { terminalRow, workflowDetail, workflowItemRow, workflowStepRow } from '../test-data'
import {
  projectKeys,
  sessionKeys,
  subscriptionKeys,
  templateKeys,
  terminalKeys,
  triggerKeys,
  workflowKeys,
} from './api'
import {
  invalidateForEvent,
  openProjectFromPath,
  openSessionFromPath,
  openStepFromPath,
  openTerminalFromPath,
  openSessionOnScreen,
  openWorkflowFromPath,
  openWorkflowOnScreen,
  queryKeysForEvent,
  type LiveEvent,
  type OpenSession,
} from './live'

function change(overrides: Partial<SessionChange> = {}): SessionChange {
  return { source: 'omp', session_id: 's1', kind: 'updated', ...overrides }
}

function terminalChange(overrides: Partial<TerminalChange> = {}): TerminalChange {
  return { terminal_id: 't1', project_id: 12, ...overrides }
}

function workflowChange(overrides: Partial<WorkflowChange> = {}): WorkflowChange {
  return { workflow_id: 5, project_id: 12, ...overrides }
}

function triggerChange(overrides: Partial<TriggerChange> = {}): TriggerChange {
  return { project_id: 12, name: 'nightly', ...overrides }
}

describe('the trigger queries', () => {
  it("a trigger-change touches the changed project's trigger list and details and the Trigger pause, and nothing else", () => {
    const keys = queryKeysForEvent(
      { type: 'trigger-change', change: triggerChange({ project_id: 12 }) },
      null,
      '13',
    )

    expect(keys).toEqual([['triggers', 12], ['triggers', 'pause']])
  })

  it("a workflow-change touches its project's triggers, since a Workflow's end changes their deferred state", () => {
    const keys = queryKeysForEvent(
      { type: 'workflow-change', change: workflowChange({ project_id: 12 }) },
      null,
      null,
    )

    expect(keys).toContainEqual(['triggers', 12])
  })

  it.each(['resync', 'reconnect'] as const)('%s touches every trigger query', (type) => {
    expect(queryKeysForEvent({ type }, null, null)).toContainEqual(['triggers'])
  })

  it('a session-change or terminal-change leaves the trigger queries alone', () => {
    const events: LiveEvent[] = [
      { type: 'session-change', change: change() },
      { type: 'terminal-change', change: terminalChange() },
    ]

    for (const event of events) {
      expect(queryKeysForEvent(event, null, '12').some((key) => key[0] === 'triggers')).toBe(false)
    }
  })

  it('invalidates a cached trigger list and detail of the project on a trigger-change, not those of another project', () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(triggerKeys.list(12), [])
    queryClient.setQueryData(triggerKeys.detail(12, 'nightly'), null)
    queryClient.setQueryData(triggerKeys.list(13), [])

    invalidateForEvent(
      queryClient,
      { type: 'trigger-change', change: triggerChange({ project_id: 12 }) },
      null,
      null,
    )

    expect(queryClient.getQueryState(triggerKeys.list(12))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(triggerKeys.detail(12, 'nightly'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(triggerKeys.list(13))?.isInvalidated).toBe(false)
  })
})

describe('the trigger queries kept in a QueryClient', () => {
  function cachedTriggers() {
    const queryClient = new QueryClient()
    queryClient.setQueryData(triggerKeys.list(12), [])
    queryClient.setQueryData(triggerKeys.detail(12, 'nightly'), null)
    queryClient.setQueryData(triggerKeys.list(13), [])
    queryClient.setQueryData(triggerKeys.detail(13, 'nightly'), null)
    queryClient.setQueryData(triggerKeys.pause(), { paused: false, since: null })
    return queryClient
  }

  function invalidated(queryClient: QueryClient) {
    return [
      triggerKeys.list(12),
      triggerKeys.detail(12, 'nightly'),
      triggerKeys.list(13),
      triggerKeys.detail(13, 'nightly'),
      triggerKeys.pause(),
    ].map((key) => queryClient.getQueryState(key)?.isInvalidated)
  }

  it("a workflow-change refreshes the list and the pages of its project's triggers and no other project's", () => {
    const queryClient = cachedTriggers()

    invalidateForEvent(
      queryClient,
      { type: 'workflow-change', change: workflowChange({ project_id: 12 }) },
      null,
      null,
    )

    expect(invalidated(queryClient)).toEqual([true, true, false, false, false])
  })

  it.each(['resync', 'reconnect'] as const)('%s refreshes every trigger query', (type) => {
    const queryClient = cachedTriggers()

    invalidateForEvent(queryClient, { type }, null, null)

    expect(invalidated(queryClient)).toEqual([true, true, true, true, true])
  })

  it('a session-change leaves every trigger query alone', () => {
    const queryClient = cachedTriggers()

    invalidateForEvent(queryClient, { type: 'session-change', change: change() }, null, '12')

    expect(invalidated(queryClient)).toEqual([false, false, false, false, false])
  })
})

describe('queryKeysForEvent', () => {
  it('touches the session and project lists for a session-change with nothing open', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, null)

    expect(keys).toEqual([['sessions'], ['projects'], ['template-workflows'], ['activity'], ['home', 'workflows']])
  })

  it('touches the list and the open session when the change names it', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, openSession, null)

    expect(keys).toEqual([
      ['sessions'],
      ['projects'],
      ['sessions', 'omp', 's1'],
      ['directory-diff', 'omp', 's1'],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
    ])
  })

  it('leaves the open session alone when the change names another session', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 'other' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ session_id: 's1' }) },
      openSession,
      null,
    )

    expect(keys).toEqual([['sessions'], ['projects'], ['template-workflows'], ['activity'], ['home', 'workflows']])
  })

  it('leaves the open session alone when the change names the same session id under another source', () => {
    const openSession: OpenSession = { source: 'claude-code', sessionId: 's1' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ source: 'omp', session_id: 's1' }) },
      openSession,
      null,
    )

    expect(keys).toEqual([['sessions'], ['projects'], ['template-workflows'], ['activity'], ['home', 'workflows']])
  })

  it('touches the open project page on any session-change, since the event does not name a project', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, '12')

    expect(keys).toEqual([
      ['sessions'],
      ['projects'],
      ['projects', '12'],
      ['project-repository', 12],
      ['project-start-points', 12],
      ['project-stats', 12],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
    ])
  })

  it("touches the open project's Repository status on a terminal-change or workflow-change of that project, not of another", () => {
    const terminal = (project_id: number) =>
      queryKeysForEvent(
        { type: 'terminal-change', change: terminalChange({ project_id }) },
        null,
        '12',
      )
    const workflow = (project_id: number) =>
      queryKeysForEvent(
        { type: 'workflow-change', change: workflowChange({ project_id }) },
        null,
        '12',
      )

    expect(terminal(12)).toContainEqual(projectKeys.repository(12))
    expect(workflow(12)).toContainEqual(projectKeys.repository(12))
    expect(terminal(13)).not.toContainEqual(projectKeys.repository(12))
    expect(workflow(13)).not.toContainEqual(projectKeys.repository(12))
  })

  it("touches the open project's Start points like its Repository status: on a session-change, and on a terminal-change or workflow-change of that project only", () => {
    const startPoints = projectKeys.startPoints(12)
    const keys = (event: Parameters<typeof queryKeysForEvent>[0]) =>
      queryKeysForEvent(event, null, '12')

    expect(keys({ type: 'session-change', change: change() })).toContainEqual(startPoints)
    expect(keys({ type: 'resync' })).toContainEqual(startPoints)
    expect(keys({ type: 'reconnect' })).toContainEqual(startPoints)
    expect(
      keys({ type: 'terminal-change', change: terminalChange({ project_id: 12 }) }),
    ).toContainEqual(startPoints)
    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 12 }) }),
    ).toContainEqual(startPoints)
    expect(
      keys({ type: 'terminal-change', change: terminalChange({ project_id: 13 }) }),
    ).not.toContainEqual(startPoints)
    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 13 }) }),
    ).not.toContainEqual(startPoints)
  })

  it("touches the open project's Stats on a session-change and a workflow-change of that project, not on a Terminal change nor another project's", () => {
    const stats = projectKeys.stats(12)
    const keys = (event: Parameters<typeof queryKeysForEvent>[0]) =>
      queryKeysForEvent(event, null, '12')

    expect(keys({ type: 'session-change', change: change() })).toContainEqual(stats)
    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 12 }) }),
    ).toContainEqual(stats)
    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 13 }) }),
    ).not.toContainEqual(stats)
    expect(
      keys({ type: 'terminal-change', change: terminalChange({ project_id: 12 }) }),
    ).not.toContainEqual(stats)
  })

  it("touches the open project's Project context on a workflow-change of that project, not on a session nor a Terminal change nor another project's", () => {
    const context = projectKeys.context(12)
    const keys = (event: Parameters<typeof queryKeysForEvent>[0]) =>
      queryKeysForEvent(event, null, '12')

    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 12 }) }),
    ).toContainEqual(context)
    expect(
      keys({ type: 'workflow-change', change: workflowChange({ project_id: 13 }) }),
    ).not.toContainEqual(context)
    expect(keys({ type: 'session-change', change: change() })).not.toContainEqual(context)
    expect(
      keys({ type: 'terminal-change', change: terminalChange({ project_id: 12 }) }),
    ).not.toContainEqual(context)
    expect(keys({ type: 'resync' })).toContainEqual(context)
  })

  it('touches the open "No project" page like any other project page', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, 'none')

    // "No project" has no repository: nothing to read, nothing to invalidate.
    expect(keys).toEqual([
      ['sessions'],
      ['projects'],
      ['projects', 'none'],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
    ])
  })

  it('touches every query key on a resync, Terminal and Workflow keys included', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'resync' }, openSession, null)).toEqual([
      ['sessions'],
      ['projects'],
      ['terminals'],
      ['workflows'],
      ['sessions', 'omp', 's1'],
      ['directory-diff', 'omp', 's1'],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
      ['subscriptions'],
      ['triggers'],
    ])
    expect(queryKeysForEvent({ type: 'resync' }, null, '12')).toEqual([
      ['sessions'],
      ['projects'],
      ['terminals'],
      ['workflows'],
      ['projects', '12'],
      ['project-repository', 12],
      ['project-start-points', 12],
      ['project-context', 12],
      ['project-stats', 12],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
      ['subscriptions'],
      ['triggers'],
    ])
    expect(queryKeysForEvent({ type: 'resync' }, null, null)).toEqual([
      ['sessions'],
      ['projects'],
      ['terminals'],
      ['workflows'],
      ['template-workflows'],
      ['activity'],
      ['home', 'workflows'],
      ['subscriptions'],
      ['triggers'],
    ])
  })

  it('treats a stream reconnection exactly like a resync', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'reconnect' }, openSession, '12', 't1', 5)).toEqual(
      queryKeysForEvent({ type: 'resync' }, openSession, '12', 't1', 5),
    )
    expect(queryKeysForEvent({ type: 'reconnect' }, null, null)).toEqual(
      queryKeysForEvent({ type: 'resync' }, null, null),
    )
  })

  it("touches the changed project's Workflow list and the session list on a workflow-change with nothing open", () => {
    const keys = queryKeysForEvent(
      { type: 'workflow-change', change: workflowChange({ project_id: 12 }) },
      null,
      null,
    )

    expect(keys).toEqual([['workflows', 'list', 12], ['sessions'], ['template-workflows', 12], ['activity'], ['home', 'workflows'], ['triggers', 12]])
  })

  it('touches the open Workflow page only when the change names it', () => {
    const named = queryKeysForEvent(
      { type: 'workflow-change', change: workflowChange({ workflow_id: 5 }) },
      null,
      null,
      null,
      5,
    )
    const other = queryKeysForEvent(
      { type: 'workflow-change', change: workflowChange({ workflow_id: 6 }) },
      null,
      null,
      null,
      5,
    )

    expect(named).toEqual([
      ['workflows', 'list', 12],
      ['workflows', 'detail', 5],
      ['sessions'],
      ['template-workflows', 12],
      ['activity'],
      ['home', 'workflows'],
      ['triggers', 12],
    ])
    expect(other).toEqual([['workflows', 'list', 12], ['sessions'], ['template-workflows', 12], ['activity'], ['home', 'workflows'], ['triggers', 12]])
  })

  it("touches the open session page and the open project page on any workflow-change, since a step's session may just have been linked", () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    const keys = queryKeysForEvent(
      { type: 'workflow-change', change: workflowChange() },
      openSession,
      '12',
    )

    expect(keys).toEqual([
      ['workflows', 'list', 12],
      ['sessions'],
      ['sessions', 'omp', 's1'],
      ['directory-diff', 'omp', 's1'],
      ['projects', '12'],
      ['project-repository', 12],
      ['project-start-points', 12],
      ['project-context', 12],
      ['project-stats', 12],
      ['template-workflows', 12],
      ['activity'],
      ['home', 'workflows'],
      ['triggers', 12],
    ])
  })

  it('touches the session list and the changed project\'s Terminal list on a terminal-change with nothing open', () => {
    const keys = queryKeysForEvent({ type: 'terminal-change', change: terminalChange() }, null, null)

    expect(keys).toEqual([['sessions'], ['terminals', 'list', 12]])
  })

  it('touches the open Terminal only when the change names it', () => {
    const named = queryKeysForEvent(
      { type: 'terminal-change', change: terminalChange({ terminal_id: 't1' }) },
      null,
      null,
      't1',
    )
    const other = queryKeysForEvent(
      { type: 'terminal-change', change: terminalChange({ terminal_id: 't2' }) },
      null,
      null,
      't1',
    )

    expect(named).toEqual([['sessions'], ['terminals', 'list', 12], ['terminals', 'detail', 't1']])
    expect(other).toEqual([['sessions'], ['terminals', 'list', 12]])
  })

  it('touches the open session page and the open project page on any terminal-change, since a new current session may have become launched', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 'unrelated' }

    const keys = queryKeysForEvent(
      { type: 'terminal-change', change: terminalChange({ project_id: 12 }) },
      openSession,
      '99',
    )

    expect(keys).toEqual([
      ['sessions'],
      ['terminals', 'list', 12],
      ['sessions', 'omp', 'unrelated'],
      ['directory-diff', 'omp', 'unrelated'],
      ['projects', '99'],
    ])
  })
})

describe('the Subscriptions query', () => {
  const subscriptionChange: SubscriptionChange = { source: 'claude-code' }
  const OTHER_EVENTS: LiveEvent[] = [
    { type: 'session-change', change: change() },
    { type: 'terminal-change', change: terminalChange() },
    { type: 'workflow-change', change: workflowChange() },
  ]

  it('is the only thing a subscription-change touches, whatever page is open', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(
      queryKeysForEvent({ type: 'subscription-change', change: subscriptionChange }, null, null),
    ).toEqual([['subscriptions']])
    expect(
      queryKeysForEvent(
        { type: 'subscription-change', change: subscriptionChange },
        openSession,
        '12',
        't1',
        5,
      ),
    ).toEqual([['subscriptions']])
  })

  it('is touched by a resync and by a stream reconnection', () => {
    for (const type of ['resync', 'reconnect'] as const) {
      expect(queryKeysForEvent({ type }, null, null)).toContainEqual(subscriptionKeys.list())
    }
  })

  it('is touched by no other event', () => {
    for (const event of OTHER_EVENTS) {
      expect(queryKeysForEvent(event, null, '12'), event.type).not.toContainEqual(
        subscriptionKeys.list(),
      )
    }
  })

  it('invalidates the cached query on a subscription-change and leaves the sessions alone', () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(subscriptionKeys.list(), [])
    queryClient.setQueryData(sessionKeys.list(), [])

    invalidateForEvent(
      queryClient,
      { type: 'subscription-change', change: subscriptionChange },
      null,
      null,
    )

    expect(queryClient.getQueryState(subscriptionKeys.list())?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(sessionKeys.list())?.isInvalidated).toBe(false)
  })

  it('reads again once after a read in flight, however many events arrive meanwhile, without cancelling it', async () => {
    let reads = 0
    const releases: (() => void)[] = []
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, {
      queryKey: subscriptionKeys.list(),
      queryFn: () => {
        reads += 1
        return new Promise<string[]>((resolve) => releases.push(() => resolve([])))
      },
    })
    const unsubscribe = observer.subscribe(() => {})
    const release = async () => {
      releases.splice(0).forEach((resolve) => resolve())
      await new Promise((resolve) => setTimeout(resolve, 10))
    }
    await release()
    expect(reads).toBe(1)
    const event: LiveEvent = { type: 'subscription-change', change: subscriptionChange }

    invalidateForEvent(queryClient, event, null, null)
    invalidateForEvent(queryClient, event, null, null)
    invalidateForEvent(queryClient, event, null, null)
    expect(reads).toBe(2)
    await release()
    await release()

    expect(reads).toBe(3)
    unsubscribe()
  })
})

describe('openSessionOnScreen', () => {
  function withTerminal(terminal: Partial<TerminalRow> | null): QueryClient {
    const queryClient = new QueryClient()
    queryClient.setQueryData(
      terminalKeys.detail('t1'),
      terminal === null ? { found: false } : { found: true, terminal: terminalRow(terminal) },
    )
    return queryClient
  }

  it('is the session page\'s session when there is one', () => {
    const pathSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(openSessionOnScreen(withTerminal({ current_session: 'other' }), pathSession, 't1')).toEqual(
      pathSession,
    )
  })

  it('is the open Terminal\'s current session, under the Terminal\'s Source, on a control screen', () => {
    const queryClient = withTerminal({ source: 'claude-code', current_session: 's2' })

    expect(openSessionOnScreen(queryClient, null, 't1')).toEqual({
      source: 'claude-code',
      sessionId: 's2',
    })
  })

  it('is nothing while the Terminal is not loaded, is gone, or has no session', () => {
    expect(openSessionOnScreen(new QueryClient(), null, 't1')).toBeNull()
    expect(openSessionOnScreen(withTerminal(null), null, 't1')).toBeNull()
    expect(openSessionOnScreen(withTerminal({ current_session: null }), null, 't1')).toBeNull()
  })

  it('is nothing on any other route', () => {
    expect(openSessionOnScreen(withTerminal({ current_session: 's2' }), null, null)).toBeNull()
  })

  it('lets a session-change refresh the graph of the Terminal\'s current session, and only that one', () => {
    const queryClient = withTerminal({ source: 'omp', current_session: 's2' })
    const currentKey = sessionKeys.detail('omp', 's2')
    const otherKey = sessionKeys.detail('omp', 'other')
    queryClient.setQueryData(currentKey, { found: false })
    queryClient.setQueryData(otherKey, { found: false })

    invalidateForEvent(
      queryClient,
      { type: 'session-change', change: change({ session_id: 's2' }) },
      openSessionOnScreen(queryClient, null, 't1'),
      null,
      't1',
    )

    expect(queryClient.getQueryState(currentKey)?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(otherKey)?.isInvalidated).toBe(false)
  })
})

describe('invalidateForEvent', () => {
  it('invalidates a cached Timeline query of the open session on a session-change naming it, leaving another session untouched', () => {
    const queryClient = new QueryClient()
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }
    const openTimelineKey = sessionKeys.agent('omp', 's1', 'agent-1')
    const otherTimelineKey = sessionKeys.agent('omp', 'other', 'agent-1')
    queryClient.setQueryData(openTimelineKey, { agent_id: 'agent-1', timeline: [] })
    queryClient.setQueryData(otherTimelineKey, { agent_id: 'agent-1', timeline: [] })

    invalidateForEvent(queryClient, { type: 'session-change', change: change() }, openSession, null)

    expect(queryClient.getQueryState(openTimelineKey)?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(otherTimelineKey)?.isInvalidated).toBe(false)
  })

  it('leaves the open session\'s Timeline untouched when the change names another session', () => {
    const queryClient = new QueryClient()
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }
    const openTimelineKey = sessionKeys.agent('omp', 's1', 'agent-1')
    queryClient.setQueryData(openTimelineKey, { agent_id: 'agent-1', timeline: [] })

    invalidateForEvent(
      queryClient,
      { type: 'session-change', change: change({ session_id: 'other' }) },
      openSession,
      null,
    )

    expect(queryClient.getQueryState(openTimelineKey)?.isInvalidated).toBe(false)
  })

  it('invalidates the project list and the open project page on a session-change, leaving other queries untouched', () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(projectKeys.list(), [])
    queryClient.setQueryData(projectKeys.detail('12'), { project: {}, sessions: [] })
    queryClient.setQueryData(projectKeys.detail('none'), { project: {}, sessions: [] })
    queryClient.setQueryData(sessionKeys.detail('omp', 'other'), {})

    invalidateForEvent(queryClient, { type: 'session-change', change: change() }, null, '12')

    expect(queryClient.getQueryState(projectKeys.list())?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(projectKeys.detail('12'))?.isInvalidated).toBe(true)
    // Not open: left alone, as a session detail nobody looks at is.
    expect(queryClient.getQueryState(projectKeys.detail('none'))?.isInvalidated).toBe(false)
    expect(queryClient.getQueryState(sessionKeys.detail('omp', 'other'))?.isInvalidated).toBe(false)
  })

  it('never invalidates the template queries, whatever the event (templates are read on demand)', () => {
    const events = [
      { type: 'session-change', change: change() },
      { type: 'terminal-change', change: terminalChange({ project_id: 12 }) },
      { type: 'resync' },
      { type: 'reconnect' },
    ] as const
    for (const event of events) {
      const queryClient = new QueryClient()
      queryClient.setQueryData(projectKeys.detail('12'), { project: {}, sessions: [] })
      queryClient.setQueryData(templateKeys.list('12'), [])
      queryClient.setQueryData(templateKeys.detail('12', 'feature'), { found: false })

      invalidateForEvent(queryClient, event, null, '12')

      expect(queryClient.getQueryState(projectKeys.detail('12'))?.isInvalidated, event.type).toBe(true)
      expect(queryClient.getQueryState(templateKeys.list('12'))?.isInvalidated, event.type).toBe(false)
      expect(
        queryClient.getQueryState(templateKeys.detail('12', 'feature'))?.isInvalidated,
        event.type,
      ).toBe(false)
    }
  })

  it('invalidates every project key a declare or a hide touches', () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(projectKeys.list(), [])
    queryClient.setQueryData(projectKeys.detail('12'), { project: {}, sessions: [] })
    queryClient.setQueryData(sessionKeys.list(), [])

    queryClient.invalidateQueries({ queryKey: projectKeys.all() })

    expect(queryClient.getQueryState(projectKeys.list())?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(projectKeys.detail('12'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(sessionKeys.list())?.isInvalidated).toBe(false)
  })

  it('invalidates the Terminal list of the changed project and the open Terminal on a terminal-change, leaving other Terminal keys untouched', () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(sessionKeys.list(), [])
    queryClient.setQueryData(terminalKeys.list(12), [])
    queryClient.setQueryData(terminalKeys.list(13), [])
    queryClient.setQueryData(terminalKeys.detail('t1'), {})
    queryClient.setQueryData(terminalKeys.detail('t2'), {})

    invalidateForEvent(
      queryClient,
      { type: 'terminal-change', change: terminalChange({ terminal_id: 't1', project_id: 12 }) },
      null,
      null,
      't1',
    )

    expect(queryClient.getQueryState(sessionKeys.list())?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(terminalKeys.list(12))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(terminalKeys.detail('t1'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(terminalKeys.list(13))?.isInvalidated).toBe(false)
    expect(queryClient.getQueryState(terminalKeys.detail('t2'))?.isInvalidated).toBe(false)
  })

  it('invalidates the open session and project pages on a terminal-change, leaving the project list untouched', () => {
    const queryClient = new QueryClient()
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }
    queryClient.setQueryData(sessionKeys.detail('omp', 's1'), {})
    queryClient.setQueryData(projectKeys.detail('12'), {})
    queryClient.setQueryData(projectKeys.list(), [])

    invalidateForEvent(
      queryClient,
      { type: 'terminal-change', change: terminalChange() },
      openSession,
      '12',
    )

    expect(queryClient.getQueryState(sessionKeys.detail('omp', 's1'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(projectKeys.detail('12'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(projectKeys.list())?.isInvalidated).toBe(false)
  })

  it('invalidates every cached Terminal query on a resync and on a stream reconnection', () => {
    for (const type of ['resync', 'reconnect'] as const) {
      const queryClient = new QueryClient()
      queryClient.setQueryData(terminalKeys.list(12), [])
      queryClient.setQueryData(terminalKeys.detail('t1'), {})

      invalidateForEvent(queryClient, { type }, null, null)

      expect(queryClient.getQueryState(terminalKeys.list(12))?.isInvalidated).toBe(true)
      expect(queryClient.getQueryState(terminalKeys.detail('t1'))?.isInvalidated).toBe(true)
    }
  })
})

describe('openSessionFromPath', () => {
  it('decodes the source and session id of a session page path', () => {
    expect(openSessionFromPath('/sessions/omp/s1')).toEqual({ source: 'omp', sessionId: 's1' })
  })

  it('decodes percent-encoded segments', () => {
    expect(openSessionFromPath('/sessions/claude-code/a%2Fb')).toEqual({
      source: 'claude-code',
      sessionId: 'a/b',
    })
  })

  it('resolves the session list path to no open session', () => {
    expect(openSessionFromPath('/')).toBeNull()
  })

  it('resolves an unrelated path to no open session', () => {
    expect(openSessionFromPath('/not-a-real-path')).toBeNull()
  })
})

describe('openProjectFromPath', () => {
  it('reads the numeric id of a project page path', () => {
    expect(openProjectFromPath('/projects/12')).toBe('12')
  })

  it('reads none from the "No project" page path', () => {
    expect(openProjectFromPath('/projects/none')).toBe('none')
  })

  it("reads the project of a template page, whose Run box reads the project's Start points", () => {
    expect(openProjectFromPath('/projects/12/templates/feature-impl')).toBe('12')
    expect(openProjectFromPath('/projects/12/templates/my%20template')).toBe('12')
  })

  it('resolves the project list, the session routes and an unrelated path to no open project', () => {
    expect(openProjectFromPath('/')).toBeNull()
    expect(openProjectFromPath('/sessions')).toBeNull()
    expect(openProjectFromPath('/sessions/omp/s1')).toBeNull()
    expect(openProjectFromPath('/not-a-real-path')).toBeNull()
  })
})

describe('openTerminalFromPath', () => {
  it('reads the id of a Terminal control screen path', () => {
    expect(openTerminalFromPath('/terminals/3f2a')).toBe('3f2a')
  })

  it('decodes a percent-encoded id', () => {
    expect(openTerminalFromPath('/terminals/a%2Fb')).toBe('a/b')
  })

  it('resolves the other routes and an unrelated path to no open Terminal', () => {
    expect(openTerminalFromPath('/')).toBeNull()
    expect(openTerminalFromPath('/terminals')).toBeNull()
    expect(openTerminalFromPath('/terminals/t1/extra')).toBeNull()
    expect(openTerminalFromPath('/projects/12')).toBeNull()
    expect(openTerminalFromPath('/sessions/omp/s1')).toBeNull()
  })
})

describe('openWorkflowFromPath', () => {
  it('reads the id of a Workflow page path', () => {
    expect(openWorkflowFromPath('/workflows/42')).toBe(42)
  })

  it('resolves the other routes, a non-numeric id and an unrelated path to no open Workflow', () => {
    expect(openWorkflowFromPath('/')).toBeNull()
    expect(openWorkflowFromPath('/workflows')).toBeNull()
    expect(openWorkflowFromPath('/workflows/abc')).toBeNull()
    expect(openWorkflowFromPath('/workflows/4/extra')).toBeNull()
    expect(openWorkflowFromPath('/projects/12')).toBeNull()
  })
})

describe('invalidateForEvent, Workflows', () => {
  function withWorkflowQueries(): QueryClient {
    const queryClient = new QueryClient()
    queryClient.setQueryData(workflowKeys.list(12), [])
    queryClient.setQueryData(workflowKeys.list(13), [])
    queryClient.setQueryData(workflowKeys.detail(5), {})
    queryClient.setQueryData(workflowKeys.detail(6), {})
    queryClient.setQueryData(sessionKeys.list(), [])
    return queryClient
  }

  it("invalidates the changed project's list and the open Workflow, leaving every other Workflow query alone", () => {
    const queryClient = withWorkflowQueries()

    invalidateForEvent(
      queryClient,
      { type: 'workflow-change', change: workflowChange({ workflow_id: 5, project_id: 12 }) },
      null,
      null,
      null,
      5,
    )

    expect(queryClient.getQueryState(workflowKeys.list(12))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(workflowKeys.detail(5))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(workflowKeys.list(13))?.isInvalidated).toBe(false)
    expect(queryClient.getQueryState(workflowKeys.detail(6))?.isInvalidated).toBe(false)
    expect(queryClient.getQueryState(sessionKeys.list())?.isInvalidated).toBe(true)
  })

  it('invalidates every Workflow query on a resync and on a reconnection', () => {
    for (const type of ['resync', 'reconnect'] as const) {
      const queryClient = withWorkflowQueries()

      invalidateForEvent(queryClient, { type }, null, null)

      for (const key of [
        workflowKeys.list(12),
        workflowKeys.list(13),
        workflowKeys.detail(5),
        workflowKeys.detail(6),
      ]) {
        expect(queryClient.getQueryState(key)?.isInvalidated, `${type} ${key.join('/')}`).toBe(true)
      }
    }
  })
})

describe('invalidateForEvent, a step Terminal', () => {
  /** A client holding a step Terminal's detail and its session's main-agent
   * Timeline (the deliverable preview's query), plus another session's. */
  function withStepTerminal() {
    const queryClient = new QueryClient()
    queryClient.setQueryData(terminalKeys.detail('t1'), {
      found: true,
      terminal: terminalRow({
        id: 't1',
        source: 'omp',
        current_session: 's1',
        workflow: { id: 5, name: 'run', step_id: 'spec', item_id: null },
      }),
    })
    queryClient.setQueryData(sessionKeys.agent('omp', 's1', 'main'), { agent_id: 'main', timeline: [] })
    queryClient.setQueryData(sessionKeys.agent('omp', 'other', 'main'), { agent_id: 'main', timeline: [] })
    return queryClient
  }

  function invalidate(queryClient: QueryClient, event: LiveEvent) {
    invalidateForEvent(queryClient, event, openSessionOnScreen(queryClient, null, 't1'), null, 't1')
  }

  it("refreshes the preview's Timeline on a session-change naming the step's session only", () => {
    const queryClient = withStepTerminal()

    invalidate(queryClient, { type: 'session-change', change: change({ session_id: 's1' }) })

    expect(queryClient.getQueryState(sessionKeys.agent('omp', 's1', 'main'))?.isInvalidated).toBe(true)
    expect(queryClient.getQueryState(sessionKeys.agent('omp', 'other', 'main'))?.isInvalidated).toBe(false)
  })

  it('leaves it alone when the change names another session', () => {
    const queryClient = withStepTerminal()

    invalidate(queryClient, { type: 'session-change', change: change({ session_id: 'other' }) })

    expect(queryClient.getQueryState(sessionKeys.agent('omp', 's1', 'main'))?.isInvalidated).toBe(false)
  })

  it('refreshes it on a resync and on a reconnection', () => {
    for (const type of ['resync', 'reconnect'] as const) {
      const queryClient = withStepTerminal()

      invalidate(queryClient, { type })

      expect(
        queryClient.getQueryState(sessionKeys.agent('omp', 's1', 'main'))?.isInvalidated,
        type,
      ).toBe(true)
    }
  })
})

describe("a Step terminal's Step diff", () => {
  /** A client holding a Step terminal's detail (Workflow 5, current session
   * s1) and the Step diffs of Workflow 5 and of another Workflow. */
  function withStepTerminal(workflow: TerminalRow['workflow']) {
    const queryClient = new QueryClient()
    queryClient.setQueryData(terminalKeys.detail('t1'), {
      found: true,
      terminal: terminalRow({ id: 't1', source: 'omp', current_session: 's1', workflow }),
    })
    queryClient.setQueryData(workflowKeys.diff(5, 'spec', null), { found: true })
    queryClient.setQueryData(workflowKeys.diff(5, 'implement', 'a'), { found: true })
    queryClient.setQueryData(workflowKeys.diff(6, 'spec', null), { found: true })
    return queryClient
  }

  const stepLink = { id: 5, name: 'run', step_id: 'spec', item_id: null }

  function invalidate(queryClient: QueryClient, event: LiveEvent) {
    invalidateForEvent(
      queryClient,
      event,
      openSessionOnScreen(queryClient, null, 't1'),
      null,
      't1',
      openWorkflowOnScreen(queryClient, null, 't1'),
    )
  }

  function invalidated(queryClient: QueryClient) {
    return {
      own: queryClient.getQueryState(workflowKeys.diff(5, 'spec', null))?.isInvalidated,
      ownItem: queryClient.getQueryState(workflowKeys.diff(5, 'implement', 'a'))?.isInvalidated,
      other: queryClient.getQueryState(workflowKeys.diff(6, 'spec', null))?.isInvalidated,
    }
  }

  it("is read from the Terminal's step link in its cached detail", () => {
    expect(openWorkflowOnScreen(withStepTerminal(stepLink), null, 't1')).toBe(5)
  })

  it('is the Workflow page when one is open, whatever the Terminal', () => {
    expect(openWorkflowOnScreen(withStepTerminal(stepLink), 6, null)).toBe(6)
    expect(openWorkflowOnScreen(withStepTerminal(stepLink), 6, 't1')).toBe(6)
  })

  it('is nothing for a launched session, an unloaded or a gone Terminal, or on another route', () => {
    expect(openWorkflowOnScreen(withStepTerminal(null), null, 't1')).toBeNull()
    expect(openWorkflowOnScreen(new QueryClient(), null, 't1')).toBeNull()
    const gone = new QueryClient()
    gone.setQueryData(terminalKeys.detail('t1'), { found: false })
    expect(openWorkflowOnScreen(gone, null, 't1')).toBeNull()
    expect(openWorkflowOnScreen(withStepTerminal(stepLink), null, null)).toBeNull()
  })

  it("is invalidated by a workflow-change naming the Terminal's Workflow, not another's", () => {
    const queryClient = withStepTerminal(stepLink)

    invalidate(queryClient, { type: 'workflow-change', change: workflowChange({ workflow_id: 5 }) })

    expect(invalidated(queryClient)).toEqual({ own: true, ownItem: true, other: false })

    const another = withStepTerminal(stepLink)
    invalidate(another, { type: 'workflow-change', change: workflowChange({ workflow_id: 6 }) })
    expect(invalidated(another)).toEqual({ own: false, ownItem: false, other: false })
  })

  it("is invalidated by a session-change naming the Terminal's current session, not another", () => {
    const queryClient = withStepTerminal(stepLink)

    invalidate(queryClient, { type: 'session-change', change: change({ session_id: 's1' }) })

    expect(invalidated(queryClient)).toEqual({ own: true, ownItem: true, other: false })

    const another = withStepTerminal(stepLink)
    invalidate(another, { type: 'session-change', change: change({ session_id: 'other' }) })
    expect(invalidated(another)).toEqual({ own: false, ownItem: false, other: false })
  })

  it('is invalidated by a resync and by a reconnection', () => {
    for (const type of ['resync', 'reconnect'] as const) {
      const queryClient = withStepTerminal(stepLink)

      invalidate(queryClient, { type })

      expect(invalidated(queryClient), type).toEqual({ own: true, ownItem: true, other: true })
    }
  })

  it("adds no Workflow key for a launched session's Terminal", () => {
    const queryClient = withStepTerminal(null)
    const events: LiveEvent[] = [
      { type: 'session-change', change: change({ session_id: 's1' }) },
      { type: 'workflow-change', change: workflowChange({ workflow_id: 5 }) },
    ]
    for (const event of events) {
      const keys = queryKeysForEvent(
        event,
        openSessionOnScreen(queryClient, null, 't1'),
        null,
        't1',
        openWorkflowOnScreen(queryClient, null, 't1'),
      )

      expect(
        keys.filter((key) => key[0] === 'workflows' && key[1] === 'detail'),
        event.type,
      ).toEqual([])
    }
  })
})

describe('the session of the step on screen on the Workflow page', () => {
  const openStep = { workflowId: 5, stepId: 'spec' }

  /** A client holding Workflow 5, whose steps `spec` (session s1) and
   * `build` (session s2) have their last-reply Timeline cached. */
  function withWorkflow() {
    const queryClient = new QueryClient()
    queryClient.setQueryData(workflowKeys.detail(5), {
      found: true,
      workflow: workflowDetail({
        id: 5,
        steps: [
          workflowStepRow({ step: { id: 'spec' }, session: { source: 'omp', session_id: 's1' } }),
          workflowStepRow({ step: { id: 'build' }, session: { source: 'claude-code', session_id: 's2' } }),
          workflowStepRow({ step: { id: 'idle' }, session: null }),
        ],
      }),
    })
    queryClient.setQueryData(sessionKeys.agent('omp', 's1', 'main'), { agent_id: 'main', timeline: [] })
    queryClient.setQueryData(sessionKeys.agent('claude-code', 's2', 'main'), { agent_id: 'main', timeline: [] })
    return queryClient
  }

  it("is the selected step's session, under its Source", () => {
    const queryClient = withWorkflow()

    expect(openSessionOnScreen(queryClient, null, null, openStep)).toEqual({
      source: 'omp',
      sessionId: 's1',
    })
    expect(openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'build' })).toEqual({
      source: 'claude-code',
      sessionId: 's2',
    })
  })

  it('is nothing while the Workflow is not loaded or gone, for an unknown step or a step with no session', () => {
    expect(openSessionOnScreen(new QueryClient(), null, null, openStep)).toBeNull()
    const gone = new QueryClient()
    gone.setQueryData(workflowKeys.detail(5), { found: false })
    expect(openSessionOnScreen(gone, null, null, openStep)).toBeNull()
    const queryClient = withWorkflow()
    expect(openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'nope' })).toBeNull()
    expect(openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'idle' })).toBeNull()
  })

  function invalidate(queryClient: QueryClient, event: LiveEvent) {
    invalidateForEvent(
      queryClient,
      event,
      openSessionOnScreen(queryClient, null, null, openStep),
      null,
      null,
      5,
    )
  }

  it("refreshes the preview on a workflow-change, a session-change naming the step's session, a resync and a reconnection", () => {
    const events: LiveEvent[] = [
      { type: 'workflow-change', change: workflowChange({ workflow_id: 5 }) },
      { type: 'session-change', change: change({ session_id: 's1' }) },
      { type: 'resync' },
      { type: 'reconnect' },
    ]
    for (const event of events) {
      const queryClient = withWorkflow()

      invalidate(queryClient, event)

      expect(queryClient.getQueryState(sessionKeys.agent('omp', 's1', 'main'))?.isInvalidated, event.type).toBe(true)
      expect(queryClient.getQueryState(sessionKeys.agent('claude-code', 's2', 'main'))?.isInvalidated, event.type).toBe(false)
    }
  })

  it('leaves it alone on a session-change naming another session', () => {
    const queryClient = withWorkflow()

    invalidate(queryClient, { type: 'session-change', change: change({ session_id: 's2' }) })

    expect(queryClient.getQueryState(sessionKeys.agent('omp', 's1', 'main'))?.isInvalidated).toBe(false)
  })
})

describe('the session of the item on screen on the Workflow page', () => {
  function withRepeatedStep() {
    const queryClient = new QueryClient()
    queryClient.setQueryData(workflowKeys.detail(5), {
      found: true,
      workflow: workflowDetail({
        id: 5,
        steps: [
          workflowStepRow({
            step: { id: 'implement', for_each: 'tickets' },
            items: [
              workflowItemRow({ id: 't1', session: { source: 'omp', session_id: 's1' } }),
              workflowItemRow({ id: 't2', session: { source: 'omp', session_id: 's2' } }),
              workflowItemRow({ id: 't3', session: null }),
            ],
          }),
        ],
      }),
    })
    return queryClient
  }

  it("is the selected item's session, whatever the step's current one is", () => {
    const queryClient = withRepeatedStep()
    const open = (itemId: string) =>
      openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'implement', itemId })

    expect(open('t1')).toEqual({ source: 'omp', sessionId: 's1' })
    expect(open('t2')).toEqual({ source: 'omp', sessionId: 's2' })
    expect(open('t3')).toBeNull()
    expect(open('nope')).toBeNull()
  })

  it("is the step's own session for a step that does not repeat", () => {
    const queryClient = new QueryClient()
    queryClient.setQueryData(workflowKeys.detail(5), {
      found: true,
      workflow: workflowDetail({
        id: 5,
        steps: [workflowStepRow({ step: { id: 'spec' }, session: { source: 'omp', session_id: 's9' } })],
      }),
    })

    expect(openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'spec' })).toEqual({
      source: 'omp',
      sessionId: 's9',
    })
  })

  it('is none for a repeated step shown without an item: its sessions are its items\'', () => {
    const queryClient = withRepeatedStep()
    const row = queryClient.getQueryData<{ workflow: { steps: { session: unknown }[] } }>(workflowKeys.detail(5))
    if (row) row.workflow.steps[0].session = { source: 'omp', session_id: 'of-step' }

    expect(
      openSessionOnScreen(queryClient, null, null, { workflowId: 5, stepId: 'implement' }),
    ).toBeNull()
  })

  it('reads the item from the query string', () => {
    expect(openStepFromPath('/workflows/5', '?step=implement&item=t2')).toEqual({
      workflowId: 5,
      stepId: 'implement',
      itemId: 't2',
    })
    expect(openStepFromPath('/workflows/5', '?step=implement')).toEqual({
      workflowId: 5,
      stepId: 'implement',
      itemId: null,
    })
    expect(openStepFromPath('/workflows/5', '?item=t2')).toBeNull()
  })
})

describe("the open session's Directory diff", () => {
  const openSession: OpenSession = { source: 'omp', sessionId: 's1' }
  const diffKeys = sessionKeys.diffs('omp', 's1')

  it('is touched, every base at once, by an event that concerns the open session', () => {
    const events: LiveEvent[] = [
      { type: 'session-change', change: change() },
      { type: 'terminal-change', change: terminalChange() },
      { type: 'workflow-change', change: workflowChange() },
      { type: 'resync' },
      { type: 'reconnect' },
    ]
    for (const event of events) {
      expect(queryKeysForEvent(event, openSession, null)).toContainEqual(diffKeys)
    }
  })

  it('is left alone by a change of another session, and when no session is open', () => {
    const other: LiveEvent = { type: 'session-change', change: change({ session_id: 'other' }) }

    expect(queryKeysForEvent(other, openSession, null)).not.toContainEqual(diffKeys)
    expect(queryKeysForEvent({ type: 'resync' }, null, null)).not.toContainEqual(diffKeys)
  })

  describe('read through a live query', () => {
    /** An observer on the open session's Branch diff, each read held until released. */
    function watch() {
      let reads = 0
      const releases: (() => void)[] = []
      const queryClient = new QueryClient()
      const observer = new QueryObserver(queryClient, {
        queryKey: sessionKeys.diff('omp', 's1', 'branch'),
        queryFn: () => {
          reads += 1
          return new Promise<string>((resolve) => releases.push(() => resolve('diff')))
        },
      })
      const unsubscribe = observer.subscribe(() => {})
      const release = async () => {
        releases.splice(0).forEach((resolve) => resolve())
        await new Promise((resolve) => setTimeout(resolve, 10))
      }
      return { queryClient, reads: () => reads, release, unsubscribe }
    }
    const event: LiveEvent = { type: 'session-change', change: change() }

    it('reads again once on an event', async () => {
      const { queryClient, reads, release, unsubscribe } = watch()
      await release()
      expect(reads()).toBe(1)

      invalidateForEvent(queryClient, event, openSession, null)
      await release()

      expect(reads()).toBe(2)
      unsubscribe()
    })

    it('neither cancels nor doubles a read in flight: a burst of events costs one read after it', async () => {
      const { queryClient, reads, release, unsubscribe } = watch()
      await release()

      invalidateForEvent(queryClient, event, openSession, null)
      invalidateForEvent(queryClient, event, openSession, null)
      invalidateForEvent(queryClient, event, openSession, null)
      expect(reads()).toBe(2)
      await release()
      await release()

      expect(reads()).toBe(3)
      unsubscribe()
    })
  })
})

describe("the open project's Start points", () => {
  const event: LiveEvent = { type: 'session-change', change: change() }

  /** An observer on the project's Start points, each read held until released. */
  function watch() {
    let reads = 0
    const releases: (() => void)[] = []
    const queryClient = new QueryClient()
    const observer = new QueryObserver(queryClient, {
      queryKey: projectKeys.startPoints(12),
      queryFn: () => {
        reads += 1
        return new Promise<string[]>((resolve) => releases.push(() => resolve([])))
      },
    })
    const unsubscribe = observer.subscribe(() => {})
    const release = async () => {
      releases.splice(0).forEach((resolve) => resolve())
      await new Promise((resolve) => setTimeout(resolve, 10))
    }
    return { queryClient, reads: () => reads, release, unsubscribe }
  }

  it('reads again once on an event', async () => {
    const { queryClient, reads, release, unsubscribe } = watch()
    await release()
    expect(reads()).toBe(1)

    invalidateForEvent(queryClient, event, null, '12')
    await release()

    expect(reads()).toBe(2)
    unsubscribe()
  })

  it('neither cancels nor doubles a read in flight: a burst of events costs one read after it', async () => {
    const { queryClient, reads, release, unsubscribe } = watch()
    await release()

    invalidateForEvent(queryClient, event, null, '12')
    invalidateForEvent(queryClient, event, null, '12')
    invalidateForEvent(queryClient, event, null, '12')
    expect(reads()).toBe(2)
    await release()
    await release()

    expect(reads()).toBe(3)
    unsubscribe()
  })
})
