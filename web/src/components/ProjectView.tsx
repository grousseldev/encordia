// A project page's content (spec #63, #72, #87, #97): the project's summary,
// its Hide or Unhide button, its "New session" button and form, its
// Terminals, its Templates (each valid one with a "Run" modal), its
// Workflows and its sessions. The data fetching, the hide, launch, run and
// close mutations belong to the page around it (`ProjectPage`). The "No project" pseudo-project has no directory, so
// it has neither the button nor the sections.

import { useState } from 'react'
import { Link } from 'react-router'
import type { ProjectDetail } from '../bindings/ProjectDetail'
import type { SessionRow } from '../bindings/SessionRow'
import type { TemplateRow } from '../bindings/TemplateRow'
import type { TerminalRow } from '../bindings/TerminalRow'
import type { WorkflowRow } from '../bindings/WorkflowRow'
import { formatProject, formatTimestamp } from '../lib/format'
import { CostText } from './CostText'
import { NewSessionForm, type NewSession } from './NewSessionForm'
import { ProjectTemplates } from './ProjectTemplates'
import { ProjectRepository, type ProjectRepositoryProps } from './ProjectRepository'
import { ProjectStatsTab, type ProjectStatsTabProps } from './ProjectStatsTab'
import { PROJECT_TABS, type ProjectTab } from '../lib/projectTab'
import { RunWorkflowDialog } from './RunWorkflowDialog'
import type { RunTemplate, WorkflowRun } from '../lib/workflowRun'
import { ProjectTerminals } from './ProjectTerminals'
import { ProjectWorkflows } from './ProjectWorkflows'
import { SessionTable } from './SessionTable'

/** The Repository section's read and its Refresh, owned by the page. */
export type RepositoryState = ProjectRepositoryProps

/** The launch form's state, owned by the page. */
export interface LaunchState {
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onSubmit: (session: NewSession) => void
  /** Forgets the last error: the form was closed. */
  onReset: () => void
}

/** The "Run" modal and its request, owned by the page, which reads the
 * open template's steps. */
export interface RunState {
  /** The template whose "Run" modal is open and its steps as read so
   * far, `null` when no modal is open. */
  open: { name: string; template: RunTemplate } | null
  /** The server's message for the last launch it refused, if any. */
  error: string | null
  /** A launch is on its way. */
  pending: boolean
  onOpen: (templateName: string) => void
  onSubmit: (templateName: string, run: WorkflowRun) => void
  /** Closes the modal and forgets the last error. */
  onClose: () => void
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
  launch: LaunchState
  run: RunState
  onCloseTerminal: (terminalId: string) => void
  /** A Terminal close is on its way. */
  closingTerminal: boolean
  repository: RepositoryState
  /** The tab on screen: Stats only for a real project. */
  tab: ProjectTab
  onTab: (tab: ProjectTab) => void
  stats: Omit<ProjectStatsTabProps, 'projectId'>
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
  launch,
  run,
  onCloseTerminal,
  closingTerminal,
  repository,
  tab,
  onTab,
  stats,
}: ProjectViewProps) {
  const { project, sessions } = detail
  const count = project.session_count
  const canHide = project.id !== null
  const [formOpen, setFormOpen] = useState(false)
  // The template whose "Run" modal is open, if any.
  const runOpen = run.open

  function closeForm() {
    launch.onReset()
    setFormOpen(false)
  }

  return (
    <main className="mx-auto max-w-5xl p-8">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold">
            {formatProject(project.root)}
            {project.hidden && (
              <span className="ml-3 rounded bg-neutral-200 px-1.5 py-0.5 align-middle text-xs font-normal text-neutral-700">
                hidden
              </span>
            )}
          </h1>
          {project.root !== null && <p className="mt-1 text-neutral-500">{project.root}</p>}
        </div>
        {canHide && (
          <button
            type="button"
            disabled={pending}
            onClick={() => onSetHidden(!project.hidden)}
            className="shrink-0 rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
          >
            {project.hidden ? 'Unhide project' : 'Hide project'}
          </button>
        )}
      </div>
      {error !== null && <p className="mt-2 text-red-600">{error}</p>}

      <p className="mt-4 flex gap-6 text-sm">
        <span>{`${count} session${count === 1 ? '' : 's'}`}</span>
        <span>{`Last activity ${formatTimestamp(project.last_activity)}`}</span>
        <span>
          Cost <CostText cost={project.cost} />
        </span>
      </p>

      {project.id !== null && (
        <div role="tablist" className="mt-4 flex gap-1 border-b border-neutral-200">
          {PROJECT_TABS.map(([value, label]) => (
            <button
              key={value}
              type="button"
              role="tab"
              aria-selected={tab === value}
              onClick={() => onTab(value)}
              className={`-mb-px border-b-2 px-3 py-1 ${
                tab === value
                  ? 'border-neutral-900 font-medium'
                  : 'border-transparent text-neutral-500 hover:text-neutral-900'
              }`}
            >
              {label}
            </button>
          ))}
        </div>
      )}
      {tab === 'stats' && project.id !== null ? (
        <ProjectStatsTab {...stats} projectId={project.id} />
      ) : (
        <>
          {project.id !== null && project.root !== null && <ProjectRepository {...repository} />}
          {project.id !== null && project.root !== null && (
            <section className="mt-6">
              <div className="flex items-center justify-between gap-4">
                <h2 className="text-lg font-semibold">Terminals</h2>
                {!formOpen && (
                  <button
                    type="button"
                    onClick={() => setFormOpen(true)}
                    className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
                  >
                    New session
                  </button>
                )}
              </div>
              {formOpen && (
                <NewSessionForm
                  root={project.root}
                  worktrees={detail.worktrees}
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

          {project.id !== null && project.root !== null && (
            <ProjectTemplates projectId={project.id} templates={templates} onRun={run.onOpen} />
          )}
          {runOpen !== null && project.root !== null && (
            <RunWorkflowDialog
              templateName={runOpen.name}
              root={project.root}
              worktrees={detail.worktrees}
              template={runOpen.template}
              error={run.error}
              pending={run.pending}
              onSubmit={(choice) => run.onSubmit(runOpen.name, choice)}
              onClose={run.onClose}
            />
          )}

          {project.id !== null && project.root !== null && <ProjectWorkflows workflows={workflows} />}

          {sessions.length === 0 ? (
            <p className="mt-6 text-neutral-500">
              No session in this project yet. Sessions run in it show up here as serve indexes them.
            </p>
          ) : (
            <SessionTable rows={sessions} showProject={false} />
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
    <main className="mx-auto max-w-3xl p-8">
      <h1 className="text-2xl font-semibold">Project not found</h1>
      <p className="mt-2 text-neutral-500">No project {projectId}.</p>
      <p className="mt-4">
        <Link to="/" className="underline">
          Back to the project list
        </Link>
      </p>
    </main>
  )
}
