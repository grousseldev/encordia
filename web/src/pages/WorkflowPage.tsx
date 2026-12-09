// The `/workflows/{workflowId}` route (milestone 6, spec #97): a Workflow's
// header (with its Stop button, or Resume once it is stopped, spec #123, and
// its "Cancel workflow" button, milestone 6g, spec #238), then the frozen template's step graph with
// each step's status and a side panel for the step `?step=<id>` selects (or
// the item `?item=<item>` of a repeated step, spec #123), where a step
// waiting for its gate is approved or refused and a step with a Terminal is
// opened, reopened, taken over or ended (spec #109). The panel has four
// tabs, Overview, Session (the session's thread, `?tab=session`), Usage
// (`?tab=usage`, spec #153) and Diff (what the step changed, `?tab=diff`,
// spec #177). An
// unknown or malformed id shows "workflow not found". Live:
// `workflow-change` refetches it (`live.ts`).

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback } from 'react'
import { Link, useParams, useSearchParams } from 'react-router'
import { WorkflowGraphView } from '../components/WorkflowGraphView'
import { WorkflowHeader } from '../components/WorkflowHeader'
import { WorkflowInputs } from '../components/WorkflowInputs'
import {
  cancelWorkflow,
  decideGate,
  fetchProjectDetail,
  fetchTriggerDetail,
  fetchWorkflow,
  projectKeys,
  resumeWorkflow,
  stopWorkflow,
  triggerKeys,
  workflowKeys,
} from '../lib/api'
import { formatProject } from '../lib/format'
import { endedWorkflowId } from '../lib/triggerFirings'
import { type StepPanelTab, stepPanelTab } from '../lib/stepPanelTab'
import { useTabParam } from '../lib/useTabParam'
import { useStepActions } from '../lib/useStepActions'
import { useDocumentTitle } from '../lib/useDocumentTitle'

export function WorkflowPage() {
  const { workflowId = '' } = useParams<{ workflowId: string }>()
  const [searchParams, setSearchParams] = useSearchParams()
  const queryClient = useQueryClient()
  const selectedStepId = searchParams.get('step')
  const selectedItemId = searchParams.get('item')
  // The panel's tab outlives a click on another node: watching runs one
  // after the other keeps the Session, Usage or Diff tab open.
  const [selectedTab, selectTab] = useTabParam<StepPanelTab>(stepPanelTab, 'overview')
  const id = /^\d+$/.test(workflowId) ? Number(workflowId) : null

  const workflow = useQuery({
    queryKey: workflowKeys.detail(id ?? 0),
    queryFn: () => fetchWorkflow(id ?? 0),
    enabled: id !== null,
  })
  // The project's name for the link back; the link works before it loads.
  const projectId = workflow.data?.found ? String(workflow.data.workflow.project_id) : null
  const project = useQuery({
    queryKey: projectKeys.detail(projectId ?? ''),
    queryFn: () => fetchProjectDetail(projectId ?? ''),
    enabled: projectId !== null,
  })
  // The trigger that launched the Workflow, read for the ended Workflow its
  // Subject links to (a Workflow-end trigger); the header says the rest.
  const launchedBy = workflow.data?.found ? workflow.data.workflow.trigger : null
  const trigger = useQuery({
    queryKey: triggerKeys.detail(Number(projectId ?? 0), launchedBy?.name ?? ''),
    queryFn: () => fetchTriggerDetail(Number(projectId), launchedBy?.name ?? ''),
    enabled: projectId !== null && launchedBy !== null,
  })
  // A decision is refetched whatever the server said: a `409` means the
  // step moved on, and the detail shows where.
  const decide = useMutation({
    mutationFn: decideGate,
    onSettled: () => queryClient.invalidateQueries({ queryKey: workflowKeys.detail(id ?? 0) }),
  })
  const resetDecision = decide.reset
  const stepActions = useStepActions(id ?? 0)
  const resetStepActions = stepActions.reset
  // Refetched whatever the server said: a `409` means the Workflow is over
  // already, and the detail shows how.
  const stop = useMutation({
    mutationFn: stopWorkflow,
    onSettled: () => queryClient.invalidateQueries({ queryKey: workflowKeys.detail(id ?? 0) }),
  })
  // The same for a resume: a `409` or `422` message is shown, and the detail
  // shows where the Workflow is.
  const resume = useMutation({
    mutationFn: resumeWorkflow,
    onSettled: () => queryClient.invalidateQueries({ queryKey: workflowKeys.detail(id ?? 0) }),
  })
  // A cancel is refetched whatever the server said: a `409` means the
  // Workflow is done or cancelled already, and the detail shows which. Its
  // message is shown in the confirmation, which closes on a `204` only.
  const cancel = useMutation({
    mutationFn: cancelWorkflow,
    onSettled: () => queryClient.invalidateQueries({ queryKey: workflowKeys.detail(id ?? 0) }),
  })
  const cancelWorkflowMutation = cancel.mutateAsync
  const resetCancel = cancel.reset

  const selectStep = useCallback(
    (stepId: string | null, itemId: string | null) => {
      resetDecision()
      resetStepActions()
      setSearchParams(
        (current) => {
          const next = new URLSearchParams(current)
          if (stepId === null) next.delete('step')
          else next.set('step', stepId)
          if (itemId === null) next.delete('item')
          else next.set('item', itemId)
          return next
        },
        { replace: true },
      )
    },
    [setSearchParams, resetDecision, resetStepActions],
  )

  useDocumentTitle([workflow.data?.found ? workflow.data.workflow.name : null])

  if (id === null) {
    return <WorkflowNotFound workflowId={workflowId} />
  }
  if (workflow.isPending) {
    return <p className="p-8 text-muted">Loading workflow…</p>
  }
  if (workflow.isError) {
    return <p className="p-8 text-error">Could not load this workflow. Retrying…</p>
  }
  if (!workflow.data.found) {
    return <WorkflowNotFound workflowId={workflowId} />
  }

  const detail = workflow.data.workflow
  let decisionError: string | null = null
  if (decide.data?.ok === false) decisionError = decide.data.message
  else if (decide.isError) decisionError = 'Could not send the decision. Try again.'
  let stopError: string | null = null
  if (stop.data?.ok === false) stopError = stop.data.message
  else if (stop.isError) stopError = 'Could not stop the workflow. Try again.'
  let resumeError: string | null = null
  if (resume.data?.ok === false) resumeError = resume.data.message
  else if (resume.isError) resumeError = 'Could not resume the workflow. Try again.'
  let cancelError: string | null = null
  if (cancel.data?.ok === false) cancelError = cancel.data.message
  else if (cancel.isError) cancelError = 'Could not cancel the workflow. Try again.'
  const projectLabel =
    project.data?.found === true ? formatProject(project.data.detail.project.root) : 'Project'

  return (
    <div className="flex h-full flex-col">
      <WorkflowHeader
        workflow={detail}
        endedWorkflowId={
          launchedBy === null ? null : endedWorkflowId(launchedBy, trigger.data ?? null)
        }
        projectLabel={projectLabel}
        stop={{ pending: stop.isPending, error: stopError, onStop: () => stop.mutate(detail.id) }}
        resume={{
          pending: resume.isPending,
          error: resumeError,
          onResume: () => resume.mutate(detail.id),
        }}
        cancel={{
          pending: cancel.isPending,
          error: cancelError,
          onCancel: async () => {
            try {
              return (await cancelWorkflowMutation(detail.id)).ok
            } catch {
              return false
            }
          },
          onReset: resetCancel,
        }}
      />
      <WorkflowInputs inputs={detail.inputs} />
      <WorkflowGraphView
        graphKey={`workflow/${detail.id}`}
        steps={detail.steps}
        selectedStepId={selectedStepId}
        selectedItemId={selectedItemId}
        gate={{
          pending: decide.isPending,
          error: decisionError,
          onApprove: (stepId, itemId) =>
            decide.mutate({ workflowId: detail.id, stepId, itemId, comment: null }),
          onRefuse: (stepId, itemId, comment) =>
            decide.mutate({ workflowId: detail.id, stepId, itemId, comment }),
        }}
        actions={{
          pending: stepActions.pending,
          error: stepActions.error,
          onDone: stepActions.done,
          onReopen: stepActions.reopen,
          onTakeOver: stepActions.takeOver,
          onRetry: stepActions.retry,
        }}
        onSelectStep={selectStep}
        tab={selectedTab}
        workflowId={detail.id}
        onSelectTab={selectTab}
      />
    </div>
  )
}

function WorkflowNotFound({ workflowId }: { workflowId: string }) {
  return (
    <main className="mx-auto max-w-7xl p-8">
      <h1 className="font-display text-2xl font-semibold">Workflow not found</h1>
      <p className="mt-2 text-muted">No workflow {workflowId}.</p>
      <p className="mt-4">
        <Link to="/projects" className="underline">
          Back to the projects
        </Link>
      </p>
    </main>
  )
}
