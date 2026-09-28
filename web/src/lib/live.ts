// Live refresh via SSE (spec #46/#50): a pure mapper from a Session
// change (or a resync) to the query keys it should invalidate, plus the
// one hook that opens `/api/events` for the whole app and invalidates
// through it. TanStack Query only refetches an invalidated query in full
// when it is on screen (its own default), so this never patches cached
// data and never disturbs a query nobody is looking at.

import { useQueryClient, type QueryKey } from '@tanstack/react-query'
import { useEffect, useRef } from 'react'
import { useLocation } from 'react-router'
import type { SessionChange } from '../bindings/SessionChange'
import { sessionKeys } from './api'

/** The session page currently open, if any: what a `session-change` is
 * compared against. `null` on the list page or any other route. */
export interface OpenSession {
  source: string
  sessionId: string
}

/** One `/api/events` occurrence, already told apart from the raw SSE
 * event name: a Session change, a server-sent `resync`, or the app's own
 * event stream reconnecting after an `error` (spec #50: treated exactly
 * like a `resync`, since a change made while disconnected has no other
 * way to reach the client -- there is no `Last-Event-ID` replay). */
export type LiveEvent =
  | { type: 'session-change'; change: SessionChange }
  | { type: 'resync' }
  | { type: 'reconnect' }

/**
 * The query keys `event` should invalidate, given the session page
 * currently open (`null` on the list page or any other route).
 *
 * `session-change` always touches the session list, and additionally the
 * open session's own key when the change names it. `resync` and
 * `reconnect` touch every query key the app ever holds: the list, and
 * the open session if there is one.
 */
export function queryKeysForEvent(event: LiveEvent, openSession: OpenSession | null): QueryKey[] {
  const keys: QueryKey[] = [sessionKeys.list()]
  const touchesOpenSession =
    openSession !== null &&
    (event.type !== 'session-change' ||
      (event.change.source === openSession.source &&
        event.change.session_id === openSession.sessionId))
  if (touchesOpenSession && openSession !== null) {
    keys.push(sessionKeys.detail(openSession.source, openSession.sessionId))
  }
  return keys
}

/** The open session, from a route pathname (`location.pathname`, so
 * `?agent=` never enters it): `/sessions/{source}/{session_id}`
 * decoded, else `null`. */
export function openSessionFromPath(pathname: string): OpenSession | null {
  const match = /^\/sessions\/([^/]+)\/([^/]+)$/.exec(pathname)
  if (!match) return null
  return { source: decodeURIComponent(match[1]), sessionId: decodeURIComponent(match[2]) }
}

/**
 * Opens one `EventSource` on `/api/events` for the whole app's lifetime
 * (call once, at the top: `App`) and invalidates through
 * `queryKeysForEvent` as events arrive. Not itself unit-tested: spec
 * #46's Testing Decisions leave the `EventSource` wiring to manual
 * verification, in a Node test environment with no `EventSource`
 * anyway; `queryKeysForEvent` carries the tested behaviour.
 */
export function useLiveSync(): void {
  const queryClient = useQueryClient()
  const location = useLocation()
  const openSessionRef = useRef<OpenSession | null>(null)

  // Kept in a ref, updated from its own effect rather than during render,
  // so the event-stream effect below can read the latest open session
  // without depending on (and so reopening the `EventSource` on) it.
  useEffect(() => {
    openSessionRef.current = openSessionFromPath(location.pathname)
  }, [location.pathname])

  useEffect(() => {
    function invalidate(event: LiveEvent) {
      for (const queryKey of queryKeysForEvent(event, openSessionRef.current)) {
        queryClient.invalidateQueries({ queryKey, exact: true })
      }
    }

    const source = new EventSource('/api/events')
    // Set on `error` (the connection dropped) and consumed on the next
    // `open` (the browser's automatic reconnect succeeded): exactly a
    // reconnection, as opposed to the stream's first connection, which
    // never fires `error` first.
    let reconnecting = false

    source.addEventListener('open', () => {
      if (reconnecting) {
        reconnecting = false
        invalidate({ type: 'reconnect' })
      }
    })
    source.addEventListener('error', () => {
      reconnecting = true
    })
    source.addEventListener('session-change', (event) => {
      const change = JSON.parse((event as MessageEvent<string>).data) as SessionChange
      invalidate({ type: 'session-change', change })
    })
    source.addEventListener('resync', () => {
      invalidate({ type: 'resync' })
    })

    return () => source.close()
  }, [queryClient])
}
