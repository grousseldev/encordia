import { QueryClient } from '@tanstack/react-query'
import { describe, expect, it } from 'vitest'
import type { SessionChange } from '../bindings/SessionChange'
import { projectKeys, sessionKeys } from './api'
import {
  invalidateForEvent,
  openProjectFromPath,
  openSessionFromPath,
  queryKeysForEvent,
  type OpenSession,
} from './live'

function change(overrides: Partial<SessionChange> = {}): SessionChange {
  return { source: 'omp', session_id: 's1', kind: 'updated', ...overrides }
}

describe('queryKeysForEvent', () => {
  it('touches the session and project lists for a session-change with nothing open', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, null)

    expect(keys).toEqual([['sessions'], ['projects']])
  })

  it('touches the list and the open session when the change names it', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, openSession, null)

    expect(keys).toEqual([['sessions'], ['projects'], ['sessions', 'omp', 's1']])
  })

  it('leaves the open session alone when the change names another session', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 'other' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ session_id: 's1' }) },
      openSession,
      null,
    )

    expect(keys).toEqual([['sessions'], ['projects']])
  })

  it('leaves the open session alone when the change names the same session id under another source', () => {
    const openSession: OpenSession = { source: 'claude-code', sessionId: 's1' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ source: 'omp', session_id: 's1' }) },
      openSession,
      null,
    )

    expect(keys).toEqual([['sessions'], ['projects']])
  })

  it('touches the open project page on any session-change, since the event does not name a project', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, '12')

    expect(keys).toEqual([['sessions'], ['projects'], ['projects', '12']])
  })

  it('touches the open "No project" page like any other project page', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null, 'none')

    expect(keys).toEqual([['sessions'], ['projects'], ['projects', 'none']])
  })

  it('touches every query key on a resync', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'resync' }, openSession, null)).toEqual([
      ['sessions'],
      ['projects'],
      ['sessions', 'omp', 's1'],
    ])
    expect(queryKeysForEvent({ type: 'resync' }, null, '12')).toEqual([
      ['sessions'],
      ['projects'],
      ['projects', '12'],
    ])
    expect(queryKeysForEvent({ type: 'resync' }, null, null)).toEqual([['sessions'], ['projects']])
  })

  it('treats a stream reconnection exactly like a resync', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'reconnect' }, openSession, '12')).toEqual(
      queryKeysForEvent({ type: 'resync' }, openSession, '12'),
    )
    expect(queryKeysForEvent({ type: 'reconnect' }, null, null)).toEqual(
      queryKeysForEvent({ type: 'resync' }, null, null),
    )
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

  it('resolves the project list, the session routes and an unrelated path to no open project', () => {
    expect(openProjectFromPath('/')).toBeNull()
    expect(openProjectFromPath('/sessions')).toBeNull()
    expect(openProjectFromPath('/sessions/omp/s1')).toBeNull()
    expect(openProjectFromPath('/not-a-real-path')).toBeNull()
  })
})
