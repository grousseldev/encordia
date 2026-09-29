// Live refresh via SSE (spec #46/#50): a pure mapper from a Session
// change (or a resync) to the query keys it should invalidate, plus the
// one hook that opens `/api/events` for the whole app and invalidates
// through it. TanStack Query only refetches an invalidated query in full
// when it is on screen (its own default), so this never patches cached
// data and never disturbs a query nobody is looking at.

import { hashKey, useQueryClient, type QueryClient, type QueryKey } from '@tanstack/react-query'
import { useEffect, useRef } from 'react'
import { useLocation } from 'react-router'
import type { SessionChange } from '../bindings/SessionChange'
import { projectKeys, sessionKeys } from './api'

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
 * The query keys `event` should invalidate, given the session page and
 * the project page currently open (`null` on any other route).
 *
 * `session-change` always touches the session list and the project list
 * (a change moves a project's count, last activity and cost, and can
 * create the project). It touches the open session's own key when the
 * change names it, and the open project page whichever project the change
 * belongs to: the event does not say, and one refetch is cheap (spec #63).
 * `resync` and `reconnect` touch every query key the app ever holds: the
 * lists, and the open session and project page if there are any.
 */
export function queryKeysForEvent(
  event: LiveEvent,
  openSession: OpenSession | null,
  openProjectId: string | null,
): QueryKey[] {
  const keys: QueryKey[] = [sessionKeys.list(), projectKeys.list()]
  const touchesOpenSession =
    openSession !== null &&
    (event.type !== 'session-change' ||
      (event.change.source === openSession.source &&
        event.change.session_id === openSession.sessionId))
  if (touchesOpenSession && openSession !== null) {
    keys.push(sessionKeys.detail(openSession.source, openSession.sessionId))
  }
  if (openProjectId !== null) {
    keys.push(projectKeys.detail(openProjectId))
  }
  return keys
}

/**
 * Invalidates every query key `queryKeysForEvent` returns for `event`,
 * given the currently open session and project page.
 *
 * The list keys (`sessionKeys.list()`, `projectKeys.list()`, see
 * `LIST_KEYS`) match only themselves: a `session-change` naming another
 * session must not disturb the open session's own queries, and the project
 * list key is a prefix of every project page's. A detail key uses TanStack
 * Query's prefix match instead, so it also invalidates any query nested
 * under it -- today, the open agent's Timeline (`sessionKeys.agent`, spec
 * #54/#59) -- without `queryKeysForEvent` itself having to know about it.
 *
 * Exported so `live.test.ts` can exercise it against a real
 * `QueryClient`; `useLiveSync` itself stays the untested `EventSource`
 * wiring.
 */
export function invalidateForEvent(
  queryClient: QueryClient,
  event: LiveEvent,
  openSession: OpenSession | null,
  openProjectId: string | null,
): void {
  for (const queryKey of queryKeysForEvent(event, openSession, openProjectId)) {
    queryClient.invalidateQueries({ queryKey, exact: LIST_KEYS[hashKey(queryKey)] === true })
  }
}

/** The list keys `invalidateForEvent` matches exactly, never as a prefix,
 * by their TanStack Query hash. */
const LIST_KEYS: Record<string, true> = {
  [hashKey(sessionKeys.list())]: true,
  [hashKey(projectKeys.list())]: true,
}

/** The open session, from a route pathname (`location.pathname`, so
 * `?agent=` never enters it): `/sessions/{source}/{session_id}`
 * decoded, else `null`. */
export function openSessionFromPath(pathname: string): OpenSession | null {
  const match = /^\/sessions\/([^/]+)\/([^/]+)$/.exec(pathname)
  if (!match) return null
  return { source: decodeURIComponent(match[1]), sessionId: decodeURIComponent(match[2]) }
}

/** The open project page's route segment (a numeric id or `none`), from a
 * route pathname: `/projects/{project_id}`, else `null`. */
export function openProjectFromPath(pathname: string): string | null {
  const match = /^\/projects\/([^/]+)$/.exec(pathname)
  return match ? decodeURIComponent(match[1]) : null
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
  const openProjectRef = useRef<string | null>(null)

  // Kept in refs, updated from their own effect rather than during render,
  // so the event-stream effect below can read the latest open session and
  // project page without depending on (and so reopening the `EventSource`
  // on) them.
  useEffect(() => {
    openSessionRef.current = openSessionFromPath(location.pathname)
    openProjectRef.current = openProjectFromPath(location.pathname)
  }, [location.pathname])

  useEffect(() => {
    function invalidate(event: LiveEvent) {
      invalidateForEvent(queryClient, event, openSessionRef.current, openProjectRef.current)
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
