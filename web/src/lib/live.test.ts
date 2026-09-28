import { describe, expect, it } from 'vitest'
import type { SessionChange } from '../bindings/SessionChange'
import { openSessionFromPath, queryKeysForEvent, type OpenSession } from './live'

function change(overrides: Partial<SessionChange> = {}): SessionChange {
  return { source: 'omp', session_id: 's1', kind: 'updated', ...overrides }
}

describe('queryKeysForEvent', () => {
  it('touches only the list for a session-change with no session open', () => {
    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, null)

    expect(keys).toEqual([['sessions']])
  })

  it('touches the list and the open session when the change names it', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    const keys = queryKeysForEvent({ type: 'session-change', change: change() }, openSession)

    expect(keys).toEqual([
      ['sessions'],
      ['sessions', 'omp', 's1'],
    ])
  })

  it('touches only the list when the change names another session', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 'other' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ session_id: 's1' }) },
      openSession,
    )

    expect(keys).toEqual([['sessions']])
  })

  it('touches only the list when the change names the same session id under another source', () => {
    const openSession: OpenSession = { source: 'claude-code', sessionId: 's1' }

    const keys = queryKeysForEvent(
      { type: 'session-change', change: change({ source: 'omp', session_id: 's1' }) },
      openSession,
    )

    expect(keys).toEqual([['sessions']])
  })

  it('touches every query key on a resync', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'resync' }, openSession)).toEqual([
      ['sessions'],
      ['sessions', 'omp', 's1'],
    ])
    expect(queryKeysForEvent({ type: 'resync' }, null)).toEqual([['sessions']])
  })

  it('treats a stream reconnection exactly like a resync', () => {
    const openSession: OpenSession = { source: 'omp', sessionId: 's1' }

    expect(queryKeysForEvent({ type: 'reconnect' }, openSession)).toEqual(
      queryKeysForEvent({ type: 'resync' }, openSession),
    )
    expect(queryKeysForEvent({ type: 'reconnect' }, null)).toEqual(
      queryKeysForEvent({ type: 'resync' }, null),
    )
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
