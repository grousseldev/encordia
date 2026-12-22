// A project page's content (spec #63, #72, #87, #97, #236): the project's
// summary, its Hide or Unhide button and, above the tabs, its session count,
// last activity and cost. The tabs are Overview (its Repository, its
// Terminals with the "New session" button and form, its Templates, each valid
// one with a "Run" modal), Workflows, Stats and Sessions. The data fetching,
// the hide, launch, run and close mutations belong to the page around it
// (`ProjectPage`). The "No project" pseudo-project has no directory, so it has
// neither the button nor the tabs: it shows its sessions only.

import { useState } from 'react'
import { Link } from 'react-router'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import type { SessionRow } from '../bindings/SessionRow'
import type { StartPoint } from '../bindings/StartPoint'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { TriggerRow } from '../bindings/TriggerRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { fetchTriggerText, type LaunchBody, type WorkflowPlace } from '../lib/api'
import type { ArmTarget } from '../lib/triggerArming'
import { formatProject, formatTimestamp } from '../lib/format'
import { CostText } from './CostText'
import { NewSessionForm } from './NewSessionForm'
import { ProjectIncludes, type IncludesState } from './ProjectIncludes'
import { ProjectTemplates } from './ProjectTemplates'
import { ProjectRepository, type ProjectRepositoryState } from './ProjectRepository'
import { ProjectContextTab, type ProjectContextTabProps } from './ProjectContextTab'
import { ProjectStatsTab, type ProjectStatsTabProps } from './ProjectStatsTab'
import { PROJECT_TABS, type ProjectTab } from '../lib/projectTab'
import { RunWorkflowDialog } from './RunWorkflowDialog'
import type { RunTemplate, WorkflowRun } from '../lib/workflowRun'
import { ProjectTerminals } from './ProjectTerminals'
import { ProjectTriggers, type TriggerPauseControl } from './ProjectTriggers'
import { ArmTriggerDialog } from './ArmTriggerDialog'
import { ProjectWorkflows } from './ProjectWorkflows'
import { SessionTable } from './SessionTable'
import { Tabs } from './Tabs'

/** The Repository section's read and its Refresh, owned by the page. */
export type RepositoryState = ProjectRepositoryState

/** The launch form's state, owned by the page. */
export interface LaunchState {
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (session: LaunchBody) => void
  /** Forgets the last error: the form was closed. */
  onReset: () => void
}

/** The "Run" modal and its request, owned by the page, which reads the
 * open template's steps. */
export interface RunState {
  /** The template whose "Run" modal is open and its steps as read so
   * far, `null` when no modal is open. */
  open: { name: string; template: RunTemplate } | null
  /** The project's Start points for a new Workflow worktree, `null` until
   * read, or why they could not be (read only while the modal is open). */
  startPoints: { points: StartPoint[] | null; error: string | null }
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onOpen: (templateName: string) => void
  onSubmit: (templateName: string, run: WorkflowRun) => void
  /** Closes the modal and forgets the last error. */
  onClose: () => void
}

/** The "Triggers" section, its arming dialog and their requests, owned by
 * the page, which reads the open trigger's detail. */
export interface TriggersState {
  /** The project's triggers, `null` while they load. */
  triggers: TriggerRow[] | null
  /** Why the list could not be read, if it could not. */
  error: string | null
  /** Why the last Disarm failed, if it did. */
  actionError: string | null
  /** A Disarm is on its way. */
  busy: boolean
  /** The Trigger pause and its switch. */
  pause: TriggerPauseControl
  onDisarm: (name: string) => void
  /** The arming dialog: the trigger it is open for and its detail as read so
   * far, `null` when it is closed. */
  arm: {
    /** The Start ref (`start_from`) of the open trigger's template, if any. */
    startFrom: string | null
    open: { name: string; target: ArmTarget } | null
    /** The project's Start points for a new Workflow worktree, `null` until
     * read, or why they could not be (read only while a modal is open). */
    startPoints: { points: StartPoint[] | null; error: string | null }
    /** The server's message for the last arm it refused, if any. */
    error: string | null
    /** An arm request is on its way. */
    pending: boolean
    onOpen: (name: string) => void
    onSubmit: (
      name: string,
      request: { fingerprint: string; place: WorkflowPlace; includeCurrent?: boolean },
    ) => void
    /** Closes the dialog and forgets the last error. */
    onClose: () => void
  }
}

export interface ProjectViewProps {
  detail: ProjectDetail
  /** Hides (`true`) or unhides (`false`) the project. */
  onSetHidden: (hidden: boolean) => void
  /** A hide or unhide is on its way. */
  pending: boolean
  /** Why the last hide or unhide failed, if it did. */
  error?: string | null
  /** Every archived session, the source of the model suggestions. */
  sessions: SessionRow[]
  /** The project's Terminals. */
  terminals: TerminalRow[]
  /** The project's templates, `null` while they load. */
  templates: TemplateRow[] | null
  /** The project's Workflows, newest first, `null` while they load. */
  workflows: WorkflowRow[] | null
  includes: IncludesState
  launch: LaunchState
  run: RunState
  triggers: TriggersState
  onCloseTerminal: (terminalId: string) => void
  /** A Terminal close is on its way. */
  closingTerminal: boolean
  repository: RepositoryState
  /** The tab on screen; "No project" has no tabs and shows its sessions. */
  tab: ProjectTab
  onTab: (tab: ProjectTab) => void
  stats: Omit<ProjectStatsTabProps, 'projectId'>
  context: Omit<ProjectContextTabProps, 'projectId'>
}

export function ProjectView({
  detail,
  onSetHidden,
  pending,
  error = null,
  sessions: archivedSessions,
  terminals,
  templates,
  workflows,
  includes,
  launch,
  run,
  triggers,
  onCloseTerminal,
  closingTerminal,
  repository,
  tab,
  onTab,
  stats,
  context,
}: ProjectViewProps) {
  const { project, sessions } = detail
  const count = project.session_count
  const projectId = project.id
  const canHide = projectId !== null
  const [formOpen, setFormOpen] = useState(false)
  // The template whose "Run" modal is open, if any.
  const runOpen = run.open
  const armOpen = triggers.arm.open

  function closeForm() {
    launch.onReset()
    setFormOpen(false)
  }

  return (
    <main className="mx-auto max-w-7xl p-8">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h1 className="font-display text-2xl font-semibold">
            {formatProject(project.root)}
            {project.hidden && (
              <span className="ml-3 rounded bg-surface-2 px-1.5 py-0.5 align-middle text-xs font-normal text-text">
                hidden
              </span>
            )}
          </h1>
          {project.root !== null && <p className="mt-1 text-muted">{project.root}</p>}
        </div>
        {canHide && (
          <button
            type="button"
            disabled={pending}
            onClick={() => onSetHidden(!project.hidden)}
            className="shrink-0 btn-secondary px-3 py-1 text-sm disabled:opacity-50"
          >
            {project.hidden ? 'Unhide project' : 'Hide project'}
          </button>
        )}
      </div>
      {error !== null && <p className="mt-2 text-error">{error}</p>}

      <p className="mt-4 flex gap-6 text-sm">
        <span>{`${count} session${count === 1 ? '' : 's'}`}</span>
        <span>{`Last activity ${formatTimestamp(project.last_activity)}`}</span>
        <span>
          Cost <CostText cost={project.cost} />
        </span>
      </p>

      {project.id !== null && (
        <Tabs tabs={PROJECT_TABS} value={tab} onChange={onTab} className="mt-4" />
      )}
      {project.id === null || tab === 'sessions' ? (
        sessions.length === 0 ? (
          <p className="mt-6 text-muted">
            No session in this project yet. Sessions run in it show up here as serve indexes them.
          </p>
        ) : (
          <SessionTable rows={sessions} showProject={false} />
        )
      ) : tab === 'stats' ? (
        <ProjectStatsTab {...stats} projectId={project.id} />
      ) : tab === 'context' ? (
        <ProjectContextTab {...context} projectId={project.id} />
      ) : tab === 'workflows' ? (
        project.root !== null && <ProjectWorkflows workflows={workflows} />
      ) : (
        <>
          {project.root !== null && project.id !== null && (
            <ProjectRepository {...repository} projectId={project.id} />
          )}
          {project.root !== null && (
            <section className="mt-6">
              <div className="flex items-center justify-between gap-4">
                <h2 className="font-display text-lg font-semibold">Terminals</h2>
                {!formOpen && (
                  <button
                    type="button"
                    onClick={() => setFormOpen(true)}
                    className="btn-secondary px-3 py-1 text-sm"
                  >
                    New session
                  </button>
                )}
              </div>
              {formOpen && (
                <NewSessionForm
                  root={project.root}
                  worktrees={detail.worktrees}
                  repository={repository}
                  sessions={archivedSessions}
                  error={launch.error}
                  pending={launch.pending}
                  onSubmit={launch.onSubmit}
                  onCancel={closeForm}
                />
              )}
              <ProjectTerminals
                terminals={terminals}
                onClose={onCloseTerminal}
                closing={closingTerminal}
              />
            </section>
          )}

          {project.root !== null && <ProjectIncludes {...includes} />}
          {project.root !== null && (
            <ProjectTemplates
              projectId={project.id}
              templates={templates}
              workflows={workflows}
              onRun={run.onOpen}
            />
          )}
          {project.root !== null && project.id !== null && (
            <ProjectTriggers
              projectId={project.id}
              triggers={triggers.triggers}
              error={triggers.error}
              actionError={triggers.actionError}
              busy={triggers.busy}
              pause={triggers.pause}
              onArm={triggers.arm.onOpen}
              onDisarm={triggers.onDisarm}
            />
          )}
          {armOpen !== null && project.root !== null && projectId !== null && (
            <ArmTriggerDialog
              name={armOpen.name}
              root={project.root}
              worktrees={detail.worktrees}
              startFrom={triggers.arm.startFrom}
              worktreeReads={{
                statuses: repository.statuses,
                repositoryError: repository.error,
                startPoints: triggers.arm.startPoints.points,
                startPointsError: triggers.arm.startPoints.error,
              }}
              target={armOpen.target}
              loadText={(path) => fetchTriggerText(projectId, armOpen.name, path)}
              error={triggers.arm.error}
              pending={triggers.arm.pending}
              onSubmit={(request) => triggers.arm.onSubmit(armOpen.name, request)}
              onClose={triggers.arm.onClose}
            />
          )}
          {runOpen !== null && project.root !== null && (
            <RunWorkflowDialog
              templateName={runOpen.name}
              root={project.root}
              worktrees={detail.worktrees}
              worktreeReads={{
                statuses: repository.statuses,
                repositoryError: repository.error,
                startPoints: run.startPoints.points,
                startPointsError: run.startPoints.error,
              }}
              template={runOpen.template}
              error={run.error}
              pending={run.pending}
              onSubmit={(choice) => run.onSubmit(runOpen.name, choice)}
              onClose={run.onClose}
            />
          )}
        </>
      )}
    </main>
  )
}

/** A project id (or a stale link) the API answered `404` for: told apart
 * from an empty project. */
export function ProjectNotFound({ projectId }: { projectId: string }) {
  return (
    <main className="mx-auto max-w-7xl p-8">
      <h1 className="font-display text-2xl font-semibold">Project not found</h1>
      <p className="mt-2 text-muted">No project {projectId}.</p>
      <p className="mt-4">
        <Link to="/projects" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
