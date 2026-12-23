// Typed client for the HTTP API `encordia serve` exposes (spec #39, #46,
// #63, #72, #97). Both segments of a session URL are percent-encoded when built, on
// the way in here and when a screen links to a session. Every call goes
// through `apiFetch`, so a `401` (missing or stale access token, ADR 0004)
// reaches the app whichever screen made the call.

import type { AgentTimeline } from '../bindings/AgentTimeline'
import type { BlobContent } from '../bindings/BlobContent'
import type { Activity } from '../bindings/Activity'
import type { DirectoryDiff } from '../bindings/DirectoryDiff'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import type { InProgressWorkflowRow } from '../bindings/InProgressWorkflowRow'
import type { ProjectContext } from '../bindings/ProjectContext'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import type { ProjectRow } from '../bindings/ProjectRow'
import type { ProjectStats } from '../bindings/ProjectStats'
import type { RepositoryStatus } from '../bindings/RepositoryStatus'
import type { SessionDetail } from '../bindings/SessionDetail'
import type { SessionRow } from '../bindings/SessionRow'
import type { StartPoint } from '../bindings/StartPoint'
import type { SourceKind } from '../bindings/SourceKind'
import type { StepDiff } from '../bindings/StepDiff'
import type { SubscriptionRow } from '../bindings/SubscriptionRow'
import type { IncludesBody } from '../bindings/IncludesBody'
import type { TemplateDetail } from '../bindings/TemplateDetail'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { TemplateWorkflowRow } from '../bindings/TemplateWorkflowRow'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { TriggerText } from '../bindings/TriggerText'
import type { TriggerPause } from '../bindings/TriggerPause'
import type { TriggerRow } from '../bindings/TriggerRow'
import type { WorkflowDetail } from '../bindings/WorkflowDetail'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import type { WorktreeRemovalRefusal } from '../bindings/WorktreeRemovalRefusal'
import type { TerminalSource } from './terminal'
import { markUnauthorized, UnauthorizedError } from './auth'
import { armingBody, armRefusal } from './triggerArming'

/** The first element of every `sessionKeys.diff` key. */
export const DIRECTORY_DIFF_KEY_ROOT = 'directory-diff'

export const sessionKeys = {
  list: () => ['sessions'] as const,
  detail: (source: string, sessionId: string) => ['sessions', source, sessionId] as const,
  /** Nested under `detail`, so TanStack Query's prefix match on the
   * detail key (`live.ts`'s `invalidateForEvent`) also invalidates the
   * open agent's Timeline on a session change (spec #54/#59). */
  agent: (source: string, sessionId: string, agentId: string) =>
    ['sessions', source, sessionId, 'agents', agentId] as const,
  /** A session's Directory diff against one base (spec #298). Its own root,
   * so the detail key's prefix never reaches it: git runs only while the tab
   * is on screen. */
  diff: (source: string, sessionId: string, base: DirectoryDiffBase) =>
    [DIRECTORY_DIFF_KEY_ROOT, source, sessionId, base] as const,
  /** Every base of a session's Directory diff: what `live.ts` invalidates. */
  diffs: (source: string, sessionId: string) => [DIRECTORY_DIFF_KEY_ROOT, source, sessionId] as const,
}

/** The first element of every `projectKeys.repository` key: what
 * `live.ts` recognises a Repository status query by. */
export const REPOSITORY_KEY_ROOT = 'project-repository'

/** The first element of every `projectKeys.startPoints` key: what `live.ts`
 * recognises a project's Start points query by, to refresh it without
 * cancelling a read in flight, as the Repository status's. */
export const START_POINTS_KEY_ROOT = 'project-start-points'

/** The first element of every `projectKeys.stats` key: what `live.ts`
 * recognises a project's Stats query by, to refresh it without cancelling
 * a read in flight, as the Repository status's. */
export const PROJECT_STATS_KEY_ROOT = 'project-stats'

/** The first element of every `projectKeys.context` key: what `live.ts`
 * recognises a project's Project context query by, to refresh it without
 * cancelling a read in flight, as the Stats'. */
export const PROJECT_CONTEXT_KEY_ROOT = 'project-context'

/** The first element of every `activityKeys.period` key: what `live.ts`
 * recognises the Home's Activity query by, to refresh it without cancelling
 * a read in flight, as the project's Stats. */
export const ACTIVITY_KEY_ROOT = 'activity'

export const activityKeys = {
  /** The Home's Activity over the Period `[from, to)` (RFC 3339 instants):
   * each Period is its own query. */
  period: (from: string, to: string) => [ACTIVITY_KEY_ROOT, from, to] as const,
}

/** The first element of every `templateWorkflowsKey`: what `live.ts`
 * recognises a template's Workflows query by, to refresh it without
 * cancelling a read in flight. Its own root, so no `templateKeys` or
 * `projectKeys` prefix reaches it. */
export const TEMPLATE_WORKFLOWS_KEY_ROOT = 'template-workflows'

/** A template's Workflows tab (milestone 7c). `projectId` is the numeric
 * project id (`none` has no templates). */
export function templateWorkflowsKey(projectId: number, name: string) {
  return [TEMPLATE_WORKFLOWS_KEY_ROOT, projectId, name] as const
}

/** The first element of every `homeKeys` key: what `live.ts` recognises the
 * Home's queries by, to refresh them without cancelling a read in flight, as
 * the project Stats query's. Its own root, so no `workflowKeys` or
 * `projectKeys` prefix reaches it. */
export const HOME_KEY_ROOT = 'home'

/** The Home's queries (milestone 4a, spec #344), which cover every project. */
export const homeKeys = {
  /** The Workflows in progress of every non-hidden project. */
  workflows: () => [HOME_KEY_ROOT, 'workflows'] as const,
}

/** The first element of every `subscriptionKeys` key: what `live.ts`
 * recognises the Subscriptions query by, to refresh it without cancelling a
 * read in flight, as the Home's queries. */
export const SUBSCRIPTION_KEY_ROOT = 'subscriptions'

/** The Subscriptions query (milestone 4c, spec #353), shared by the
 * Subscriptions dialog and the Home's block. Only a `subscription-change`, a
 * `resync` and a reconnection refresh it: there is no timer in the browser. */
export const subscriptionKeys = {
  list: () => [SUBSCRIPTION_KEY_ROOT] as const,
}

export const projectKeys = {
  /** Both the list and every project page: what a declare or a hide
   * invalidates (prefix match). */
  all: () => ['projects'] as const,
  list: () => ['projects'] as const,
  /** `projectId` is the route segment: a numeric id or `none`. */
  detail: (projectId: string) => ['projects', projectId] as const,
  /** A project's Repository status (ADR 0015), under its own root so the
   * detail key's prefix never reaches it: git runs only when the page asks
   * for it. `projectId` is the numeric project id (`none` has no
   * repository). */
  repository: (projectId: number) => [REPOSITORY_KEY_ROOT, projectId] as const,
  /** A project's Start points (milestone 6j), under its own root as the
   * Repository status's. `projectId` is the numeric project id. */
  startPoints: (projectId: number) => [START_POINTS_KEY_ROOT, projectId] as const,
  /** A project's Stats tab (milestone 7c), under its own root as the
   * Repository status's. `projectId` is the numeric project id (`none` has
   * no Stats tab). */
  stats: (projectId: number) => [PROJECT_STATS_KEY_ROOT, projectId] as const,
  /** A project's Project context tab (milestone 13), under its own root as
   * the Stats'. `projectId` is the numeric project id. */
  context: (projectId: number) => [PROJECT_CONTEXT_KEY_ROOT, projectId] as const,
}

/** Template queries (milestone 5, spec #87), under their own root so no
 * `projectKeys` prefix reaches them: templates are read from the
 * repository on demand, so no SSE event (`live.ts`) and no declare or hide
 * refreshes them; they refetch on the query client's usual triggers only.
 * `projectId` is the route segment. */
export const includeKeys = {
  /** A project's Includes, as the Include cache holds them. */
  list: (projectId: number) => ['includes', projectId] as const,
}

export const templateKeys = {
  /** A project's template list. */
  list: (projectId: string) => ['templates', projectId] as const,
  /** One template of one project; its list's key is a prefix of it. */
  detail: (projectId: string, name: string) => ['templates', projectId, name] as const,
}

/** The first element of every `triggerKeys` key: what `live.ts` recognises
 * the trigger queries by (milestone 10, spec #387). Its own root, so no
 * `projectKeys` prefix reaches them: the files are read at each request. */
export const TRIGGER_KEY_ROOT = 'triggers'

export const triggerKeys = {
  /** Every trigger query of every project: what a `resync` invalidates
   * (prefix match). */
  all: () => [TRIGGER_KEY_ROOT] as const,
  /** Every trigger query of one project, list and details (prefix match);
   * `projectId` is the numeric project id (`none` has no triggers). */
  project: (projectId: number) => [TRIGGER_KEY_ROOT, projectId] as const,
  list: (projectId: number) => [TRIGGER_KEY_ROOT, projectId, 'list'] as const,
  detail: (projectId: number, name: string) =>
    [TRIGGER_KEY_ROOT, projectId, 'detail', name] as const,
  /** The global Trigger pause: no project's prefix reaches it, `live.ts`
   * touches it on every `trigger-change` and `all` covers it. */
  pause: () => [TRIGGER_KEY_ROOT, 'pause'] as const,
}

export const terminalKeys = {
  /** Every Terminal query, lists and details: what a `resync` invalidates
   * (prefix match). */
  all: () => ['terminals'] as const,
  /** One project's Terminals; `projectId` is the numeric project id
   * (a Terminal always belongs to a real project). */
  list: (projectId: number) => ['terminals', 'list', projectId] as const,
  detail: (terminalId: string) => ['terminals', 'detail', terminalId] as const,
}

/** Workflow queries (milestone 6, spec #97). `workflow-change` (`live.ts`)
 * refreshes a project's list and the open Workflow's detail. */
export const workflowKeys = {
  /** Every Workflow query, lists and details: what a `resync` invalidates
   * (prefix match). */
  all: () => ['workflows'] as const,
  /** One project's Workflows; `projectId` is the numeric project id
   * (`none` has no Workflows). */
  list: (projectId: number) => ['workflows', 'list', projectId] as const,
  detail: (workflowId: number) => ['workflows', 'detail', workflowId] as const,
  /** Every Step diff of one Workflow, nested under its detail so the
   * Workflow's `workflow-change` and a `resync` reach them (prefix match);
   * `live.ts` adds a `session-change` of the session on screen. */
  diffs: (workflowId: number) => ['workflows', 'detail', workflowId, 'diff'] as const,
  /** The Step diff of a step (`itemId` null) or of one item. */
  diff: (workflowId: number, stepId: string, itemId: string | null) =>
    ['workflows', 'detail', workflowId, 'diff', stepId, itemId ?? ''] as const,
}

/** `fetch`, except that a `401` marks the app unauthorized and throws
 * [`UnauthorizedError`]. */
async function apiFetch(input: string, init?: RequestInit): Promise<Response> {
  const response = await fetch(input, init)
  if (response.status === 401) {
    markUnauthorized()
    throw new UnauthorizedError()
  }
  return response
}

/** `GET /api/sessions`: every archived session, most recently started
 * first ([`archive::list_sessions`]'s own order). */
export async function fetchSessions(): Promise<SessionRow[]> {
  const response = await apiFetch('/api/sessions')
  if (!response.ok) {
    throw new Error(`GET /api/sessions failed: ${response.status}`)
  }
  return (await response.json()) as SessionRow[]
}

/** A `404` (unknown Source or session) is a distinct result, not a thrown
 * error: `SessionPage` shows a dedicated "not found" message for it, while
 * any other failure goes through TanStack Query's error state and default
 * retries. */
export type SessionDetailResult = { found: true; detail: SessionDetail } | { found: false }

/** `GET /api/sessions/{source}/{session_id}`. */
export async function fetchSessionDetail(
  source: string,
  sessionId: string,
): Promise<SessionDetailResult> {
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}`,
  )
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET /api/sessions/${source}/${sessionId} failed: ${response.status}`)
  }
  return { found: true, detail: (await response.json()) as SessionDetail }
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]. */
export type DirectoryDiffResult = { found: true; diff: DirectoryDiff } | { found: false }

/** `GET /api/sessions/{source}/{session_id}/diff?base=`: the Directory diff
 * of a session against `base` (spec #298). The server answers the
 * Uncommitted diff to a `branch` it cannot offer. */
export async function fetchDirectoryDiff(
  source: string,
  sessionId: string,
  base: DirectoryDiffBase,
): Promise<DirectoryDiffResult> {
  const session = `${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}`
  const url = `/api/sessions/${session}/diff?base=${base}`
  const response = await apiFetch(url)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return { found: true, diff: (await response.json()) as DirectoryDiff }
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]. */
export type AgentTimelineResult = { found: true; timeline: AgentTimeline } | { found: false }

/** `GET /api/sessions/{source}/{session_id}/agents/{agent_id}`. */
export async function fetchAgentTimeline(
  source: string,
  sessionId: string,
  agentId: string,
): Promise<AgentTimelineResult> {
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}/agents/${encodeURIComponent(agentId)}`,
  )
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(
      `GET /api/sessions/${source}/${sessionId}/agents/${agentId} failed: ${response.status}`,
    )
  }
  return { found: true, timeline: (await response.json()) as AgentTimeline }
}

/** `GET /api/projects`: every project, hidden ones included, most recent
 * activity first; the caller filters the hidden ones out. */
export async function fetchProjects(): Promise<ProjectRow[]> {
  const response = await apiFetch('/api/projects')
  if (!response.ok) {
    throw new Error(`GET /api/projects failed: ${response.status}`)
  }
  return (await response.json()) as ProjectRow[]
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]: a stale
 * project link is told apart from an empty project. */
export type ProjectDetailResult = { found: true; detail: ProjectDetail } | { found: false }

/** `GET /api/projects/{project_id}`; `projectId` is a numeric id or `none`. */
export async function fetchProjectDetail(projectId: string): Promise<ProjectDetailResult> {
  const response = await apiFetch(`/api/projects/${encodeURIComponent(projectId)}`)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET /api/projects/${projectId} failed: ${response.status}`)
  }
  return { found: true, detail: (await response.json()) as ProjectDetail }
}

/** `GET /api/projects/{project_id}/templates`: the project's templates in
 * name order, `[]` when it has none. */
export async function fetchTemplates(projectId: number): Promise<TemplateRow[]> {
  const url = `/api/projects/${projectId}/templates`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TemplateRow[]
}

/** `GET /api/projects/{project_id}/includes`: the project's Includes with
 * their cached commit, read from the Include cache only (never fetches). */
export async function fetchIncludes(projectId: number): Promise<IncludesBody> {
  const url = `/api/projects/${projectId}/includes`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as IncludesBody
}

/** `POST /api/projects/{project_id}/includes/fetch`: fetches every Include
 * into the Include cache; the answer is the list, each Include with the
 * error of its own failure. */
export async function fetchProjectIncludes(projectId: number): Promise<IncludesBody> {
  const url = `/api/projects/${projectId}/includes/fetch`
  const response = await apiFetch(url, { method: 'POST' })
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return (await response.json()) as IncludesBody
}

/** `GET /api/projects/{project_id}/triggers`: the project's triggers, in
 * name order, their files read at this request. */
export async function fetchTriggers(projectId: number): Promise<TriggerRow[]> {
  const url = `/api/projects/${projectId}/triggers`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TriggerRow[]
}

/** `GET /api/projects/{project_id}/triggers/{name}`: one trigger with its
 * texts, per-file diff and fingerprint, or `null` for a name the project has
 * neither as a file nor as an Arming. */
export async function fetchTriggerDetail(
  projectId: number,
  name: string,
): Promise<TriggerDetail | null> {
  const url = `/api/projects/${projectId}/triggers/${encodeURIComponent(name)}`
  const response = await apiFetch(url)
  if (response.status === 404) return null
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TriggerDetail
}

/** `GET /api/projects/{project_id}/triggers/{name}/text?path=`: one text of
 * the trigger with its content and diff, even one the detail only refers to. */
export async function fetchTriggerText(
  projectId: number,
  name: string,
  path: string,
): Promise<TriggerText> {
  const url = `/api/projects/${projectId}/triggers/${encodeURIComponent(name)}/text?path=${encodeURIComponent(path)}`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TriggerText
}

/** What the arming dialog sends: the trigger, the fingerprint of the files
 * the user read and where its Workflows run. */
export type ArmTriggerRequest = {
  projectId: number
  name: string
  fingerprint: string
  place: WorkflowPlace
  /** Whether the Occurrences present now launch Workflows, instead of being
   * consumed by the Baseline check; only for a trigger that has one. */
  includeCurrent?: boolean
}

/** A `404`, `409` (the files changed since the user read them, or the Start
 * point is not clean) or `422` (invalid file, unknown place) is the user's
 * to read, not a failure: its message is shown in the dialog. `stale` is the
 * `409`: the diff shown is out of date. */
export type ArmTriggerResult =
  | { ok: true; detail: TriggerDetail }
  | { ok: false; stale: boolean; message: string }

/** `POST /api/projects/{project_id}/triggers/{name}/arm`: `200` gives the
 * trigger as it is now armed. */
export async function armTrigger(request: ArmTriggerRequest): Promise<ArmTriggerResult> {
  const { projectId, name, fingerprint, place, includeCurrent } = request
  const url = `/api/projects/${projectId}/triggers/${encodeURIComponent(name)}/arm`
  const response = await apiFetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(armingBody(fingerprint, place, includeCurrent)),
  })
  if ([404, 409, 422].includes(response.status)) {
    const message = armRefusal(response.status, await response.text())
    return { ok: false, stale: response.status === 409, message }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true, detail: (await response.json()) as TriggerDetail }
}

/** `POST /api/projects/{project_id}/triggers/{name}/disarm`: `204`, also for
 * a trigger that is not armed. */
export async function disarmTrigger(request: { projectId: number; name: string }): Promise<void> {
  const url = `/api/projects/${request.projectId}/triggers/${encodeURIComponent(request.name)}/disarm`
  const response = await apiFetch(url, { method: 'POST' })
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
}

/** How a Manual check request ended: `ok` when the manager accepted it
 * (`202`: the result comes through `trigger-change`), else the server's
 * reason. */
export type CheckTriggerResult = { ok: true } | { ok: false; message: string }

/** `POST /api/projects/{project_id}/triggers/{name}/check`: a Manual check
 * ("Check now"). `404`, `409` and `422` carry their reason as text. */
export async function checkTrigger(request: {
  projectId: number
  name: string
}): Promise<CheckTriggerResult> {
  const url = `/api/projects/${request.projectId}/triggers/${encodeURIComponent(request.name)}/check`
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409, 422].includes(response.status)) {
    return { ok: false, message: (await response.text()) || `Could not check: ${response.status}` }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** `GET /api/trigger-pause`: whether every Trigger check is suspended, and
 * since when. */
export async function fetchTriggerPause(): Promise<TriggerPause> {
  const url = '/api/trigger-pause'
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TriggerPause
}

/** `PUT /api/trigger-pause`: turns the Trigger pause on or off and gives it
 * as it is now. */
export async function setTriggerPause(paused: boolean): Promise<TriggerPause> {
  const url = '/api/trigger-pause'
  const response = await apiFetch(url, {
    method: 'PUT',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ paused }),
  })
  if (!response.ok) {
    throw new Error(`PUT ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TriggerPause
}

/** `GET /api/projects/{project_id}/repository`: the Repository status of
 * the project's root, then of each of its worktrees, read from git now.
 * A route error carries the server's message, which the section shows. */
export async function fetchRepository(projectId: number): Promise<RepositoryStatus[]> {
  const url = `/api/projects/${projectId}/repository`
  const response = await apiFetch(url)
  if (!response.ok) {
    const message = (await response.text()).trim()
    const detail = message === '' ? '' : ` (${message})`
    throw new Error(`GET ${url} failed: ${response.status}${detail}`)
  }
  return (await response.json()) as RepositoryStatus[]
}

/** The Repository query of a project page: read from git at each request,
 * refetched when the browser window gets the focus back (an edit made in
 * an IDE sends no event), and by `live.ts`'s invalidations without
 * cancelling a read in flight. */
export function repositoryQuery(projectId: number, enabled = true) {
  return {
    queryKey: projectKeys.repository(projectId),
    queryFn: () => fetchRepository(projectId),
    enabled,
    refetchOnWindowFocus: true,
  }
}

/** `GET /api/projects/{project_id}/start-points`: the refs a new Workflow
 * worktree can start from (the Default branch, then the local branches),
 * each clean or with its reason, read from git now and never fetched. A
 * route error carries git's message, which the Run box shows. */
export async function fetchStartPoints(projectId: number): Promise<StartPoint[]> {
  const url = `/api/projects/${projectId}/start-points`
  const response = await apiFetch(url)
  if (!response.ok) {
    const message = (await response.text()).trim()
    const detail = message === '' ? '' : ` (${message})`
    throw new Error(`GET ${url} failed: ${response.status}${detail}`)
  }
  return (await response.json()) as StartPoint[]
}

/** The Start points query of the Run box: read only while the box is on
 * screen (`enabled`), refetched when the window gets the focus back and by
 * `live.ts`'s invalidations, which never cancel nor double a read in
 * flight. */
export function startPointsQuery(projectId: number, enabled = true) {
  return {
    queryKey: projectKeys.startPoints(projectId),
    queryFn: () => fetchStartPoints(projectId),
    enabled,
    refetchOnWindowFocus: true,
  }
}

/** `GET /api/projects/{project_id}/stats`: the project's cost over time,
 * as 15-minute UTC buckets. */
export async function fetchProjectStats(projectId: number): Promise<ProjectStats> {
  const url = `/api/projects/${projectId}/stats`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as ProjectStats
}

/** The Stats query of a project page: read only while the Stats tab is on
 * screen (`enabled`), kept live by `live.ts`'s invalidations, which never
 * cancel nor double a read in flight. */
export function projectStatsQuery(projectId: number, enabled = true) {
  return {
    queryKey: projectKeys.stats(projectId),
    queryFn: () => fetchProjectStats(projectId),
    enabled,
  }
}

/** `GET /api/projects/{project_id}/context`: the Project context read from
 * the project's `.encordia/context/` now, never written. */
export async function fetchProjectContext(projectId: number): Promise<ProjectContext> {
  const url = `/api/projects/${projectId}/context`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as ProjectContext
}

/** The Project context query of a project page: read only while its tab is
 * on screen (`enabled`), refetched when the window gets the focus back (a
 * file edited in an IDE sends no event) and by `live.ts` on a
 * `workflow-change` of the project, without cancelling a read in flight. */
export function projectContextQuery(projectId: number, enabled = true) {
  return {
    queryKey: projectKeys.context(projectId),
    queryFn: () => fetchProjectContext(projectId),
    enabled,
    refetchOnWindowFocus: true,
  }
}

/** `GET /api/stats?from=&to=`: the Activity of the Period `[from, to)`, every
 * project together. The server does every sum. */
export async function fetchActivity(from: string, to: string): Promise<Activity> {
  const url = `/api/stats?from=${encodeURIComponent(from)}&to=${encodeURIComponent(to)}`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as Activity
}

/** The Home's Activity query: kept live by `live.ts`'s invalidations, which
 * never cancel nor double a read in flight. */
export function activityQuery(from: string, to: string) {
  return {
    queryKey: activityKeys.period(from, to),
    queryFn: () => fetchActivity(from, to),
  }
}

/** `GET /api/projects/{project_id}/templates/{name}/workflows`: the
 * template's Workflows in launch order, each with its figures. A `404` is
 * an unknown template, which the page already told apart. */
export async function fetchTemplateWorkflows(
  projectId: number,
  name: string,
): Promise<TemplateWorkflowRow[]> {
  const url = `/api/projects/${projectId}/templates/${encodeURIComponent(name)}/workflows`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as TemplateWorkflowRow[]
}

/** The Workflows query of a template page: read only while the Workflows
 * tab is on screen (`enabled`), kept live by `live.ts`'s invalidations
 * (`workflow-change` of the project, `session-change`, `resync`), which
 * never cancel nor double a read in flight. */
export function templateWorkflowsQuery(projectId: number, name: string, enabled = true) {
  return {
    queryKey: templateWorkflowsKey(projectId, name),
    queryFn: () => fetchTemplateWorkflows(projectId, name),
    enabled,
  }
}

export type TemplateDetailResult = { found: true; detail: TemplateDetail } | { found: false }

/** `GET /api/projects/{project_id}/templates/{name}`; `projectId` is a
 * numeric id (`none` has no repository, so it answers `404`). Same `404`
 * -> distinct result shape as [`fetchSessionDetail`]: a stale template
 * link is told apart from an invalid template, which is a normal `200`
 * whose `errors` the page lists. */
export async function fetchTemplateDetail(
  projectId: string,
  name: string,
): Promise<TemplateDetailResult> {
  const url = `/api/projects/${encodeURIComponent(projectId)}/templates/${encodeURIComponent(name)}`
  const response = await apiFetch(url)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return { found: true, detail: (await response.json()) as TemplateDetail }
}

/** A `400` is the user's typo, not a failure: its plain-text message is
 * shown under the "Add project" field. */
export type DeclareProjectResult =
  { ok: true; project: ProjectRow } | { ok: false; message: string }

/** `POST /api/projects` `{path}`: `201` (created) and `200` (already known)
 * both give the project; `400` gives the server's message. */
export async function declareProject(path: string): Promise<DeclareProjectResult> {
  const response = await apiFetch('/api/projects', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ path }),
  })
  if (response.status === 400) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST /api/projects failed: ${response.status}`)
  }
  return { ok: true, project: (await response.json()) as ProjectRow }
}

/** `PATCH /api/projects/{project_id}` `{hidden}`: the updated project. */
export async function setProjectHidden(projectId: number, hidden: boolean): Promise<ProjectRow> {
  const response = await apiFetch(`/api/projects/${projectId}`, {
    method: 'PATCH',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ hidden }),
  })
  if (!response.ok) {
    throw new Error(`PATCH /api/projects/${projectId} failed: ${response.status}`)
  }
  return (await response.json()) as ProjectRow
}

/** `GET /api/terminals?project_id=`: the project's Terminals, most
 * recently started first. */
export async function fetchTerminals(projectId: number): Promise<TerminalRow[]> {
  const response = await apiFetch(`/api/terminals?project_id=${projectId}`)
  if (!response.ok) {
    throw new Error(`GET /api/terminals?project_id=${projectId} failed: ${response.status}`)
  }
  return (await response.json()) as TerminalRow[]
}

/** Body of a launch (`POST /api/terminals`): either a `cwd` (the project's
 * root or one of its worktrees) or a `new_worktree` (a new Session worktree,
 * ADR 0029, with an optional name for it); an absent `model` or `name` means
 * the Source's default and no Session name. */
export type LaunchBody = {
  source: TerminalSource
  model?: string
  name?: string
} & ({ cwd: string } | { new_worktree: { name?: string } })

export type LaunchRequest = { project_id: number } & LaunchBody

/** A `400` (invalid model, name, worktree name or directory), `409` (a
 * Session worktree name already taken) or `422` (program, directory,
 * repository or Default branch missing) is the user's to fix, not a
 * failure: its plain-text message is shown under the launch form. A resume
 * adds the `404` of an unknown session and the `409` of a session a Workflow
 * step is running or waiting on (the message points to the Workflow). */
export type LaunchResult = { ok: true; terminalId: string } | { ok: false; message: string }

/** `POST /api/terminals` with `body`: the new Terminal's id, or the
 * plain-text message of a refusal among `refusals`. */
async function postTerminal(body: object, refusals: number[]): Promise<LaunchResult> {
  const response = await apiFetch('/api/terminals', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(body),
  })
  if (refusals.includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST /api/terminals failed: ${response.status}`)
  }
  const { terminal_id } = (await response.json()) as { terminal_id: string }
  return { ok: true, terminalId: terminal_id }
}

/** `POST /api/terminals` for a new session: `201` gives the new Terminal's
 * id. */
export function launchTerminal(request: LaunchRequest): Promise<LaunchResult> {
  return postTerminal(request, [400, 409, 422])
}

/** Body of a resume: the session to pick up again, with an optional model
 * and Session name (an empty name keeps the session's existing one). */
export interface ResumeRequest {
  source: TerminalSource
  sessionId: string
  model?: string
  name?: string
}

/** `POST /api/terminals` for an existing session: `201` gives the new
 * Terminal's id, `200` the id of the running Terminal that already has this
 * session as its current one. */
export function resumeTerminal({
  source,
  sessionId,
  model,
  name,
}: ResumeRequest): Promise<LaunchResult> {
  return postTerminal(
    { resume: { source, session_id: sessionId }, model, name },
    [400, 404, 409, 422],
  )
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]: a stale
 * Terminal link (after a restart of `serve` or a Close) is told apart from
 * a failure. */
export type TerminalResult = { found: true; terminal: TerminalRow } | { found: false }

/** `GET /api/terminals/{terminal_id}`. */
export async function fetchTerminal(terminalId: string): Promise<TerminalResult> {
  const response = await apiFetch(`/api/terminals/${encodeURIComponent(terminalId)}`)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET /api/terminals/${terminalId} failed: ${response.status}`)
  }
  return { found: true, terminal: (await response.json()) as TerminalRow }
}

/** `DELETE /api/terminals/{terminal_id}`: closes the Terminal, killing the
 * Source if it still runs. A `404` counts as closed: someone else got
 * there first. */
export async function closeTerminal(terminalId: string): Promise<void> {
  const response = await apiFetch(`/api/terminals/${encodeURIComponent(terminalId)}`, {
    method: 'DELETE',
  })
  if (!response.ok && response.status !== 404) {
    throw new Error(`DELETE /api/terminals/${terminalId} failed: ${response.status}`)
  }
}

/** `GET /api/projects/{project_id}/workflows`: the project's Workflows,
 * newest first, `[]` when it has none. */
export async function fetchWorkflows(projectId: number): Promise<WorkflowRow[]> {
  const url = `/api/projects/${projectId}/workflows`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as WorkflowRow[]
}

/** `GET /api/workflows?status=running,waiting,stopped`: the Workflows in
 * progress of every project that is not hidden, `waiting` first, then
 * `running`, then `stopped`, the most recently launched first in each. */
export async function fetchInProgressWorkflows(): Promise<InProgressWorkflowRow[]> {
  const url = '/api/workflows?status=running,waiting,stopped'
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as InProgressWorkflowRow[]
}

/** The Home's Workflows in progress query, kept live by `live.ts`'s
 * invalidations, which never cancel nor double a read in flight. */
export function homeWorkflowsQuery() {
  return {
    queryKey: homeKeys.workflows(),
    queryFn: fetchInProgressWorkflows,
  }
}

/** `GET /api/subscriptions[?refresh=1]`: one row per Source this `serve`
 * can read the Subscription of, Claude Code then OpenCode. `refresh` asks the
 * server to measure again the tracked token-channel Sources whose last
 * measurement is old; the answer does not wait for it, the new measurement
 * arrives as a `subscription-change`. */
export async function fetchSubscriptions(refresh = false): Promise<SubscriptionRow[]> {
  const url = refresh ? '/api/subscriptions?refresh=1' : '/api/subscriptions'
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as SubscriptionRow[]
}

/** `PUT /api/subscriptions/{source}` `{tracked}`: the Source's updated row. */
export async function setSourceTracked(
  source: SourceKind,
  tracked: boolean,
): Promise<SubscriptionRow> {
  const url = `/api/subscriptions/${encodeURIComponent(source)}`
  const response = await apiFetch(url, {
    method: 'PUT',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ tracked }),
  })
  if (!response.ok) {
    throw new Error(`PUT ${url} failed: ${response.status}`)
  }
  return (await response.json()) as SubscriptionRow
}

/** Same `404` -> distinct result shape as [`fetchSessionDetail`]. */
export type WorkflowResult = { found: true; workflow: WorkflowDetail } | { found: false }

/** `GET /api/workflows/{workflow_id}`. */
export async function fetchWorkflow(workflowId: number): Promise<WorkflowResult> {
  const url = `/api/workflows/${workflowId}`
  const response = await apiFetch(url)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return { found: true, workflow: (await response.json()) as WorkflowDetail }
}

/** Same `404` -> distinct result shape as [`fetchWorkflow`]: the Workflow,
 * step or item is gone. */
export type StepDiffResult = { found: true; diff: StepDiff } | { found: false }

/** `GET /api/workflows/{id}/steps/{step_id}[/items/{item_id}]/diff`: the
 * Step diff of a step that does not repeat, or of one item (spec #177). */
export async function fetchStepDiff(
  workflowId: number,
  stepId: string,
  itemId: string | null,
): Promise<StepDiffResult> {
  const url = stepActionUrl({ workflowId, stepId, itemId }, 'diff')
  const response = await apiFetch(url)
  if (response.status === 404) {
    return { found: false }
  }
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return { found: true, diff: (await response.json()) as StepDiff }
}

/** `GET /api/workflows/{id}/blobs/{sha}`: the content of a file the Workflow's
 * diff names by its blob id (spec #338, ADR 0033). An unreadable blob is a
 * `200` with a `reason`; any other status throws. */
export async function fetchWorkflowBlob(workflowId: number, sha: string): Promise<BlobContent> {
  const url = `/api/workflows/${workflowId}/blobs/${encodeURIComponent(sha)}`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as BlobContent
}

/** `GET /api/sessions/{source}/{session_id}/blobs/{sha}`: the same for a file
 * the Directory diff of a session names, read in the session's directory. */
export async function fetchSessionBlob(
  source: string,
  sessionId: string,
  sha: string,
): Promise<BlobContent> {
  const session = `${encodeURIComponent(source)}/${encodeURIComponent(sessionId)}`
  const url = `/api/sessions/${session}/blobs/${encodeURIComponent(sha)}`
  const response = await apiFetch(url)
  if (!response.ok) {
    throw new Error(`GET ${url} failed: ${response.status}`)
  }
  return (await response.json()) as BlobContent
}

/** Where a Workflow runs: `cwd`, the project's root or one of its worktrees,
 * or `newWorktree`, a new Workflow worktree (milestone 6j, ADR 0032) started
 * from a Start point's `ref`, or `startRef`, no choice at all: the template
 * names where its Workflow worktree starts (`start_from`, spec #636). */
export type WorkflowPlace =
  | { cwd: string }
  | { newWorktree: { from: string } }
  | { startRef: true }

/** What a launch needs: the project and template to run, where it runs and
 * an optional name (the server generates one when it is absent). */
export type LaunchWorkflowRequest = {
  projectId: number
  template: string
  name?: string
  /** Workflow input id to the text the user typed for it, exactly as typed;
   * left out when the template declares no input. */
  workflowInputs?: Record<string, string>
  /** Step id to the text the user typed for that step's `input`, exactly as
   * typed; left out when no step asks for one. */
  inputs?: Record<string, string>
} & WorkflowPlace

/** A `400` (name, directory, step inputs or a Start point that is not
 * listed), `404` (project or template), `409` (a Start point that is no longer
 * clean, a Workflow worktree directory that exists) or `422` (invalid
 * template, a Source `serve` does not index, a skill or a directory that is
 * gone, no `git` or repository for a Workflow worktree)
 * is the user's to fix, not a failure: its plain-text message, several
 * lines for an invalid template's errors or the inputs' problems, is shown
 * under the Run form. */
export type LaunchWorkflowResult = { ok: true; workflowId: number } | { ok: false; message: string }

/** `POST /api/projects/{project_id}/workflows`: `201` gives the new
 * Workflow's id. */
export async function launchWorkflow(request: LaunchWorkflowRequest): Promise<LaunchWorkflowResult> {
  const { projectId, template, name, workflowInputs, inputs } = request
  const place =
    'cwd' in request
      ? { cwd: request.cwd }
      : 'newWorktree' in request
        ? { new_worktree: request.newWorktree }
        : {}
  const url = `/api/projects/${projectId}/workflows`
  const response = await apiFetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      template,
      ...place,
      name,
      workflow_inputs: workflowInputs,
      inputs,
    }),
  })
  if ([400, 404, 409, 422].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  const { id } = (await response.json()) as { id: number }
  return { ok: true, workflowId: id }
}

/** A `400` (empty comment), `404` (the Workflow or step is gone), `409`
 * (the step is no longer waiting: decided elsewhere, failed, stopped) or
 * `422` (the item's worktree is gone) is the user's to read, not a
 * failure: its plain-text message is shown in the step panel. */
export type GateResult = { ok: true } | { ok: false; message: string }

/** Which step to act on: a Workflow's id and the step's id, plus the item's
 * id for an item of a repeated step (`null` for a step that does not
 * repeat). */
export interface StepRef {
  workflowId: number
  stepId: string
  itemId: string | null
}

/** `/api/workflows/{id}/steps/{step_id}[/items/{item_id}]/{action}`: an
 * action on an item of a repeated step goes through the item route, any
 * other through the step route. */
function stepActionUrl({ workflowId, stepId, itemId }: StepRef, action: string): string {
  const step = `/api/workflows/${workflowId}/steps/${encodeURIComponent(stepId)}`
  const unit = itemId === null ? step : `${step}/items/${encodeURIComponent(itemId)}`
  return `${unit}/${action}`
}

/** The user's decision on a `waiting` step's (or item's) deliverable:
 * approve it, or refuse it with a comment for its session. */
export interface GateDecision extends StepRef {
  /** `null` approves; a comment refuses. */
  comment: string | null
}

/** `POST /api/workflows/{id}/steps/{step_id}[/items/{item_id}]/approve` or
 * `/refuse` `{comment}`: `204` when the decision was taken. */
export async function decideGate({ comment, ...step }: GateDecision): Promise<GateResult> {
  const url = stepActionUrl(step, comment === null ? 'approve' : 'refuse')
  const response = await apiFetch(
    url,
    comment === null
      ? { method: 'POST' }
      : {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ comment }),
        },
  )
  if ([400, 404, 409, 422].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** A `404` (the Workflow is gone) or `409` (it is over already: done,
 * failed or stopped) is the user's to read, not a failure: its plain-text
 * message is shown next to the Stop button. */
export type StopResult = { ok: true } | { ok: false; message: string }

/** `POST /api/workflows/{id}/stop`: `204` once the Workflow's processes
 * are gone and it is recorded as stopped. */
export async function stopWorkflow(workflowId: number): Promise<StopResult> {
  const url = `/api/workflows/${workflowId}/stop`
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** A `404` (the Workflow is gone) or `409` (it is done already, or already
 * cancelled) is the user's to read, not a failure: its plain-text message is
 * shown in the confirmation dialog. */
export type CancelResult = { ok: true } | { ok: false; message: string }

/** `POST /api/workflows/{id}/cancel`: `204` once the Workflow is cancelled
 * (a running or waiting one is stopped first, and no Source is left). */
export async function cancelWorkflow(workflowId: number): Promise<CancelResult> {
  const url = `/api/workflows/${workflowId}/cancel`
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** A `409` is a refusal the server explains in JSON (a Terminal or Workflow
 * uses the worktree, or it is locked). A `400` (the path is not one of the
 * project's worktrees any more), `404` (the project is gone), `422` (no
 * `git`, or no repository) or `500` (git failed) answers in plain text. All
 * are the user's to read, not failures: they show in the confirmation. */
export type RemoveWorktreeResult =
  | { ok: true }
  | { ok: false; refusal: WorktreeRemovalRefusal }
  | { ok: false; message: string }

/** `POST /api/projects/{id}/worktrees/remove` (milestone 6n, ADR 0041): `204`
 * once the worktree at `path` is removed, its branch kept. */
export async function removeWorktree(
  projectId: number,
  path: string,
  force: boolean,
): Promise<RemoveWorktreeResult> {
  const url = `/api/projects/${projectId}/worktrees/remove`
  const response = await apiFetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ path, force }),
  })
  if (response.status === 409) {
    return { ok: false, refusal: (await response.json()) as WorktreeRemovalRefusal }
  }
  if ([400, 404, 422, 500].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** A `404` (the Workflow is gone), `409` (it is not stopped, or its stop is
 * still ending) or `422` (a directory, Source or skill the resume needs is
 * missing) is the user's to read, not a failure: its plain-text message is
 * shown next to the Resume button. */
export type ResumeResult = { ok: true } | { ok: false; message: string }

/** `POST /api/workflows/{id}/resume`: `204` once the stopped Workflow is
 * back in progress. */
export async function resumeWorkflow(workflowId: number): Promise<ResumeResult> {
  const url = `/api/workflows/${workflowId}/resume`
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409, 422].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** A `404` (the Workflow or step is gone), `409` (the step is not failed, or
 * its Workflow is stopped: resume it first) or `422` (a directory, Source or
 * skill is missing) is the user's to read, not a failure: its plain-text
 * message is shown next to the Retry button. */
export type RetryResult = { ok: true } | { ok: false; message: string }

/** A `404` (the Workflow or step is gone) or `409` (the step is not
 * waiting for the user, or its session has no Marked reply yet, say) is the
 * user's to read, not a failure: its plain-text message is shown next to
 * the Step done button. */
export type StepDoneResult = { ok: true } | { ok: false; message: string }

/** `POST /api/workflows/{id}/steps/{step_id}[/items/{item_id}]/done`: `204`
 * once the engine took the session's last Marked reply as the deliverable. */
export async function markStepDone(step: StepRef): Promise<StepDoneResult> {
  const url = stepActionUrl(step, 'done')
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}

/** `POST /api/workflows/{id}/steps/{step_id}[/items/{item_id}]/{action}` for
 * the two routes that give a step or item a Terminal: the new (or already
 * running) Terminal's id, or the plain-text message of a refusal (`404`,
 * `409`, `422`), shown next to the button. */
async function postStepTerminal(
  step: StepRef,
  action: 'reopen' | 'takeover',
): Promise<LaunchResult> {
  const url = stepActionUrl(step, action)
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409, 422].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  const { terminal_id } = (await response.json()) as { terminal_id: string }
  return { ok: true, terminalId: terminal_id }
}

/** Reopens the Terminal of a step in its Step terminal (`201`: a new one;
 * `200`: the one that still runs the session). */
export function reopenStepTerminal(step: StepRef): Promise<LaunchResult> {
  return postStepTerminal(step, 'reopen')
}

/** Takes over an autonomous step that failed or waits for its gate (`201`). */
export function takeOverStep(step: StepRef): Promise<LaunchResult> {
  return postStepTerminal(step, 'takeover')
}

/** `POST /api/workflows/{id}/steps/{step_id}[/items/{item_id}]/retry`: `204`
 * once the failed step or item started again in a new session. */
export async function retryStep(step: StepRef): Promise<RetryResult> {
  const url = stepActionUrl(step, 'retry')
  const response = await apiFetch(url, { method: 'POST' })
  if ([404, 409, 422].includes(response.status)) {
    return { ok: false, message: await response.text() }
  }
  if (!response.ok) {
    throw new Error(`POST ${url} failed: ${response.status}`)
  }
  return { ok: true }
}
