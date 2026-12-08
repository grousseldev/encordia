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
import type { SubscriptionChange } from '../bindings/SubscriptionChange'
import type { TerminalChange } from '../bindings/TerminalChange'
import type { TriggerChange } from '../bindings/TriggerChange'
import type { WorkflowChange } from '../bindings/WorkflowChange'
import {
  ACTIVITY_KEY_ROOT,
  HOME_KEY_ROOT,
  PROJECT_CONTEXT_KEY_ROOT,
  PROJECT_STATS_KEY_ROOT,
  REPOSITORY_KEY_ROOT,
  START_POINTS_KEY_ROOT,
  SUBSCRIPTION_KEY_ROOT,
  DIRECTORY_DIFF_KEY_ROOT,
  TEMPLATE_WORKFLOWS_KEY_ROOT,
  homeKeys,
  projectKeys,
  sessionKeys,
  subscriptionKeys,
  terminalKeys,
  triggerKeys,
  workflowKeys,
  type TerminalResult,
  type WorkflowResult,
} from './api'
import { ownUnit } from './stepActions'

/** The session page currently open, if any: what a `session-change` is
 * compared against. `null` on the list page or any other route. */
export interface OpenSession {
  source: string
  sessionId: string
}

/** One `/api/events` occurrence, already told apart from the raw SSE
 * event name: a Session change, a Terminal change, a Workflow change, a
 * server-sent `resync`, or the app's own event stream reconnecting after an `error` (spec #50:
 * treated exactly like a `resync`, since a change made while disconnected
 * has no other way to reach the client -- there is no `Last-Event-ID`
 * replay). */
export type LiveEvent =
  | { type: 'session-change'; change: SessionChange }
  | { type: 'terminal-change'; change: TerminalChange }
  | { type: 'workflow-change'; change: WorkflowChange }
  | { type: 'subscription-change'; change: SubscriptionChange }
  | { type: 'trigger-change'; change: TriggerChange }
  | { type: 'resync' }
  | { type: 'reconnect' }

/**
 * The query keys `event` should invalidate, given the session page, the
 * project page, the Terminal control screen and the Workflow page currently
 * open (`null` on any other route).
 *
 * `session-change` always touches the session list and the project list
 * (a change moves a project's count, last activity and cost, and can
 * create the project). It touches the open session's own key when the
 * change names it, and the open project page whichever project the change
 * belongs to: the event does not say, and one refetch is cheap (spec #63).
 * `terminal-change` touches the session list, the changed project's
 * Terminal list, the open Terminal when the change names it, and the open
 * session and project pages: a Terminal's new current session may have
 * become launched, and the event names no session (spec #72).
 * `workflow-change` touches the changed project's Workflow list, the open
 * Workflow page when the change names it, the session list and the open
 * session and project pages: a step's session may just have been linked to
 * its Workflow, and the event names no session (spec #97).
 * `resync` and `reconnect` touch every query key the app ever holds: the
 * lists, every Terminal and Workflow query, and the open session and
 * project page if there are any.
 * The figures of milestone 7c follow their own rule: the open project's
 * Stats query on every `session-change` and on a `workflow-change` of that
 * project, and every template's Workflows query (a prefix: only those on
 * screen are read) on every `session-change` and, for that project's
 * templates, on a `workflow-change`; a `terminal-change` moves neither, and
 * `resync` and `reconnect` touch both.
 * The Home's Workflows in progress (milestone 4a, spec #344) cover every
 * project: they follow every `session-change` (a Step cost moves), every
 * `workflow-change` whichever project it names, `resync` and `reconnect`,
 * never a `terminal-change`.
 * The open session's Directory diff (spec #298, every base, a prefix) is
 * touched whenever its detail is.
 * The Home's Activity (milestone 4a, every Period, a prefix) is touched by
 * every event but a `terminal-change`.
 * The Subscriptions query (milestone 4c, spec #353) follows its own rule: a
 * `subscription-change` touches it and nothing else, `resync` and
 * `reconnect` touch it with everything, and no other event does (there is no
 * timer in the browser either: a `reset_since` shows at the next read).
 */
export function queryKeysForEvent(
  event: LiveEvent,
  openSession: OpenSession | null,
  openProjectId: string | null,
  openTerminalId: string | null = null,
  openWorkflowId: number | null = null,
): QueryKey[] {
  if (event.type === 'subscription-change') return [subscriptionKeys.list()]
  if (event.type === 'trigger-change') {
    // The pause is global: `serve` announces every armed trigger when it
    // changes, so the switch follows a change made in another tab.
    return [triggerKeys.project(event.change.project_id), triggerKeys.pause()]
  }
  const keys: QueryKey[] = []
  if (event.type === 'workflow-change') {
    keys.push(workflowKeys.list(event.change.project_id))
    if (openWorkflowId !== null && openWorkflowId === event.change.workflow_id) {
      keys.push(workflowKeys.detail(openWorkflowId))
    }
  }
  keys.push(sessionKeys.list())
  if (event.type === 'terminal-change') {
    keys.push(terminalKeys.list(event.change.project_id))
    if (openTerminalId !== null && openTerminalId === event.change.terminal_id) {
      keys.push(terminalKeys.detail(openTerminalId))
    }
  } else if (event.type !== 'workflow-change') {
    keys.push(projectKeys.list())
    if (event.type !== 'session-change') keys.push(terminalKeys.all(), workflowKeys.all())
  }
  const touchesOpenSession =
    openSession !== null &&
    (event.type !== 'session-change' ||
      (event.change.source === openSession.source &&
        event.change.session_id === openSession.sessionId))
  if (touchesOpenSession && openSession !== null) {
    keys.push(sessionKeys.detail(openSession.source, openSession.sessionId))
    // The session's Directory diff (spec #298, every base): the files it
    // lists change when the session works, so it follows the events the
    // session's own detail does. Only the one on screen is read again.
    keys.push(sessionKeys.diffs(openSession.source, openSession.sessionId))
  }
  // On the Workflow page `openSession` is the selected unit's current
  // session, on a Step terminal's screen the Terminal's: its Step diff
  // follows it (a `workflow-change` of the open Workflow reaches the diffs
  // through its detail key).
  if (touchesOpenSession && event.type === 'session-change' && openWorkflowId !== null) {
    keys.push(workflowKeys.diffs(openWorkflowId))
  }
  if (openProjectId !== null) {
    keys.push(projectKeys.detail(openProjectId))
    // The Repository status (ADR 0015) of the open project: a `session-change`
    // names no project, so it always reaches it, a Terminal or Workflow
    // change only when it is the project's own. "No project" has none.
    const repositoryId = Number(openProjectId)
    if (Number.isInteger(repositoryId)) {
      const scoped = event.type === 'terminal-change' || event.type === 'workflow-change'
      if (!scoped || event.change.project_id === repositoryId) {
        keys.push(projectKeys.repository(repositoryId))
        // The Run box's Start points (milestone 6j): a branch pushed, or
        // cleaned, changes what they list. Read only while the box is open.
        keys.push(projectKeys.startPoints(repositoryId))
      }
      // The Project context tab (milestone 13): a Workflow's work may have
      // written entries and moves "Workflows done since"; a session or a
      // Terminal change moves neither.
      if (
        event.type === 'resync' ||
        event.type === 'reconnect' ||
        (event.type === 'workflow-change' && event.change.project_id === repositoryId)
      ) {
        keys.push(projectKeys.context(repositoryId))
      }
      // The Stats tab's cost over time (milestone 7c): a new LLM call is a
      // `session-change`, a Workflow's own work a `workflow-change` of the
      // project; a Terminal change moves no cost.
      if (
        event.type !== 'terminal-change' &&
        (event.type !== 'workflow-change' || event.change.project_id === repositoryId)
      ) {
        keys.push(projectKeys.stats(repositoryId))
      }
    }
  }
  // The Workflows tab of a template page (milestone 7c): a Workflow's work is
  // a `workflow-change` of its project, a new LLM call a `session-change`
  // that names no project; no project page is open on a template page, so the
  // keys are prefixes and only the queries on screen are read again. A
  // Terminal change moves no figure.
  if (event.type === 'workflow-change') {
    keys.push([TEMPLATE_WORKFLOWS_KEY_ROOT, event.change.project_id])
  } else if (event.type !== 'terminal-change') {
    keys.push([TEMPLATE_WORKFLOWS_KEY_ROOT])
  }
  // The Home's Activity and Workflows in progress (milestone 4a): every
  // project's figures, so any session or Workflow change moves them, and no
  // project page need be open. A Terminal change moves none of them.
  if (event.type !== 'terminal-change') {
    keys.push([ACTIVITY_KEY_ROOT], homeKeys.workflows())
  }
  if (event.type === 'resync' || event.type === 'reconnect') keys.push(subscriptionKeys.list())
  // The Triggers section and a trigger page (milestone 10): a trigger's own
  // change is the early return above; a Workflow's end changes its trigger's
  // deferred state, and `resync` and `reconnect` touch every trigger query.
  if (event.type === 'workflow-change') keys.push(triggerKeys.project(event.change.project_id))
  if (event.type === 'resync' || event.type === 'reconnect') keys.push(triggerKeys.all())
  return keys
}

/**
 * Invalidates every query key `queryKeysForEvent` returns for `event`,
 * given the currently open session, project page, Terminal and Workflow.
 *
 * The list keys (`sessionKeys.list()`, `projectKeys.list()`, see
 * `LIST_KEYS`) match only themselves: a `session-change` naming another
 * session must not disturb the open session's own queries, and the project
 * list key is a prefix of every project page's. A detail key uses TanStack
 * Query's prefix match instead, so it also invalidates any query nested
 * under it -- today, the open agent's Timeline (`sessionKeys.agent`, spec
 * #54/#59) -- without `queryKeysForEvent` itself having to know about it.
 * `terminalKeys.all()` is a prefix of every Terminal key, which is what a
 * `resync` wants.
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
  openTerminalId: string | null = null,
  openWorkflowId: number | null = null,
): void {
  for (const queryKey of queryKeysForEvent(
    event,
    openSession,
    openProjectId,
    openTerminalId,
    openWorkflowId,
  )) {
    if (
      queryKey[0] === DIRECTORY_DIFF_KEY_ROOT ||
      queryKey[0] === REPOSITORY_KEY_ROOT ||
      queryKey[0] === START_POINTS_KEY_ROOT ||
      queryKey[0] === PROJECT_STATS_KEY_ROOT ||
      queryKey[0] === PROJECT_CONTEXT_KEY_ROOT ||
      queryKey[0] === ACTIVITY_KEY_ROOT ||
      queryKey[0] === TEMPLATE_WORKFLOWS_KEY_ROOT ||
      queryKey[0] === HOME_KEY_ROOT ||
      queryKey[0] === SUBSCRIPTION_KEY_ROOT
    ) {
      invalidateWithoutCancelling(queryClient, queryKey)
    } else {
      queryClient.invalidateQueries({ queryKey, exact: LIST_KEYS[hashKey(queryKey)] === true })
    }
  }
}

/** The queries whose read in flight already has a read scheduled after it. */
const rereadScheduled = new WeakSet<object>()

/**
 * Invalidates a Repository status (ADR 0015), a session's Directory diff (ADR
 * 0030), a project's Stats query, a template's Workflows query (milestone
 * 7c), a query of the Home (milestone 4a: its Workflows in progress and
 * its Activity) or the Subscriptions query (milestone 4c), every query a
 * prefix matches,
 * without ever cancelling nor doubling a read in flight: that read may have
 * run before the change the event announces, so one more read follows it,
 * however many events arrive meanwhile. A burst of events costs the read in
 * flight and one after it.
 */
function invalidateWithoutCancelling(queryClient: QueryClient, queryKey: QueryKey): void {
  // A key may be a prefix (a template's Workflows queries of a project): each
  // query it matches is read on its own.
  for (const query of queryClient.getQueryCache().findAll({ queryKey })) {
    if (query.state.fetchStatus !== 'fetching') {
      void queryClient.invalidateQueries(
        { queryKey: query.queryKey, exact: true },
        { cancelRefetch: false },
      )
      continue
    }
    if (rereadScheduled.has(query)) continue
    rereadScheduled.add(query)
    // With `cancelRefetch: false` this is the read in flight's own promise.
    void queryClient
      .refetchQueries({ queryKey: query.queryKey, exact: true }, { cancelRefetch: false })
      .then(() => {
        rereadScheduled.delete(query)
        void queryClient.invalidateQueries(
          { queryKey: query.queryKey, exact: true },
          { cancelRefetch: false },
        )
      })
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

/** The open project's route segment (a numeric id or `none`), from a route
 * pathname: `/projects/{project_id}` or one of its template pages,
 * `/projects/{project_id}/templates/{name}` (their Run box reads the
 * project's Start points), else `null`. */
export function openProjectFromPath(pathname: string): string | null {
  const match = /^\/projects\/([^/]+)(?:\/templates\/[^/]+)?$/.exec(pathname)
  return match ? decodeURIComponent(match[1]) : null
}

/** The open Terminal's id, from a route pathname: `/terminals/{terminal_id}`
 * decoded, else `null`. */
export function openTerminalFromPath(pathname: string): string | null {
  const match = /^\/terminals\/([^/]+)$/.exec(pathname)
  return match ? decodeURIComponent(match[1]) : null
}

/** The open Workflow's id, from a route pathname: `/workflows/{id}` with
 * a numeric id, else `null`. */
export function openWorkflowFromPath(pathname: string): number | null {
  const match = /^\/workflows\/(\d+)$/.exec(pathname)
  return match ? Number(match[1]) : null
}

/** The step selected (`?step=`) on the open Workflow page, and its item
 * (`?item=`) when it is one of a repeated step. */
export interface OpenStep {
  workflowId: number
  stepId: string
  itemId?: string | null
}

/** The selected step of the open Workflow page, from a route pathname and
 * its query string, else `null`. */
export function openStepFromPath(pathname: string, search: string): OpenStep | null {
  const workflowId = openWorkflowFromPath(pathname)
  const stepId = new URLSearchParams(search).get('step')
  const itemId = new URLSearchParams(search).get('item')
  return workflowId === null || stepId === null ? null : { workflowId, stepId, itemId }
}

/**
 * The session whose detail is on screen: the session page's session, else,
 * on a Terminal's control screen, the Terminal's current session (read from
 * the cached Terminal detail, whose `source` is the session's Source), else,
 * on the Workflow page, the session of the selected step (read from the
 * cached Workflow detail: its last-reply preview queries that session), else
 * `null`. `openSessionFromPath` alone misses the control screen's panel,
 * which is fed by the same session detail query but lives under
 * `/terminals/{id}`.
 */
export function openSessionOnScreen(
  queryClient: QueryClient,
  pathSession: OpenSession | null,
  openTerminalId: string | null,
  openStep: OpenStep | null = null,
): OpenSession | null {
  if (pathSession !== null) return pathSession
  if (openTerminalId === null) return openStep === null ? null : stepSession(queryClient, openStep)
  const cached = queryClient.getQueryData<TerminalResult>(terminalKeys.detail(openTerminalId))
  if (!cached?.found || cached.terminal.current_session === null) return null
  return { source: cached.terminal.source, sessionId: cached.terminal.current_session }
}

/**
 * The Workflow whose Step diff is on screen (ADR 0039): the Workflow page's
 * Workflow, else, on a Terminal's control screen, the Workflow of the
 * Terminal's step link (read from the cached Terminal detail, as
 * `openSessionOnScreen` reads its current session), else `null`. A launched
 * session's Terminal has no step link, so no Workflow key is added for it.
 */
export function openWorkflowOnScreen(
  queryClient: QueryClient,
  pathWorkflowId: number | null,
  openTerminalId: string | null,
): number | null {
  if (pathWorkflowId !== null) return pathWorkflowId
  if (openTerminalId === null) return null
  const cached = queryClient.getQueryData<TerminalResult>(terminalKeys.detail(openTerminalId))
  return cached?.found ? (cached.terminal.workflow?.id ?? null) : null
}

function stepSession(queryClient: QueryClient, openStep: OpenStep): OpenSession | null {
  const cached = queryClient.getQueryData<WorkflowResult>(workflowKeys.detail(openStep.workflowId))
  if (!cached?.found) return null
  const row = cached.workflow.steps.find((candidate) => candidate.step.id === openStep.stepId)
  const session = row === undefined ? null : ownUnit(row, openStep.itemId ?? null)?.session
  return session ? { source: session.source, sessionId: session.session_id } : null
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
  const openTerminalRef = useRef<string | null>(null)
  const openWorkflowRef = useRef<number | null>(null)
  const openStepRef = useRef<OpenStep | null>(null)

  // Kept in refs, updated from their own effect rather than during render,
  // so the event-stream effect below can read the latest open session,
  // project page and Terminal without depending on (and so reopening the
  // `EventSource` on) them.
  useEffect(() => {
    openSessionRef.current = openSessionFromPath(location.pathname)
    openProjectRef.current = openProjectFromPath(location.pathname)
    openTerminalRef.current = openTerminalFromPath(location.pathname)
    openWorkflowRef.current = openWorkflowFromPath(location.pathname)
    openStepRef.current = openStepFromPath(location.pathname, location.search)
  }, [location.pathname, location.search])

  useEffect(() => {
    function invalidate(event: LiveEvent) {
      invalidateForEvent(
        queryClient,
        event,
        openSessionOnScreen(
          queryClient,
          openSessionRef.current,
          openTerminalRef.current,
          openStepRef.current,
        ),
        openProjectRef.current,
        openTerminalRef.current,
        openWorkflowOnScreen(queryClient, openWorkflowRef.current, openTerminalRef.current),
      )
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
    source.addEventListener('terminal-change', (event) => {
      const change = JSON.parse((event as MessageEvent<string>).data) as TerminalChange
      invalidate({ type: 'terminal-change', change })
    })
    source.addEventListener('workflow-change', (event) => {
      const change = JSON.parse((event as MessageEvent<string>).data) as WorkflowChange
      invalidate({ type: 'workflow-change', change })
    })
    source.addEventListener('trigger-change', (event) => {
      const change = JSON.parse((event as MessageEvent<string>).data) as TriggerChange
      invalidate({ type: 'trigger-change', change })
    })
    source.addEventListener('subscription-change', (event) => {
      const change = JSON.parse((event as MessageEvent<string>).data) as SubscriptionChange
      invalidate({ type: 'subscription-change', change })
    })
    source.addEventListener('resync', () => {
      invalidate({ type: 'resync' })
    })

    return () => source.close()
  }, [queryClient])
}
