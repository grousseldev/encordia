// A Workflow's graph (milestone 6, spec #97): the frozen template's step
// graph, each node with its status, and the side panel of the selected step
// with what the run recorded for it, its gate and its Terminal actions. The
// caller owns the selection (the URL's `?step=` on the Workflow page) and
// the requests. A click on a step whose Terminal runs goes straight to the
// Terminal (spec #109); any other click selects the step.

import { useMemo } from 'react'
import { useNavigate } from 'react-router'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { workflowToGraph } from '../lib/graph'
import { stepClickPath } from '../lib/stepActions'
import { useLastReply } from '../lib/useLastReply'
import { useStepLayout } from '../lib/useStepLayout'
import { FlowGraph } from './FlowGraph'
import type { StepActionsProps } from './StepActions'
import { WorkflowStepPanel } from './WorkflowStepPanel'

export interface WorkflowGraphViewProps {
  /** Changes when a different Workflow opens: it remounts (and re-fits) the graph. */
  graphKey: string
  steps: WorkflowStepRow[]
  selectedStepId: string | null
  onSelectStep: (stepId: string | null) => void
  /** The gate's decisions, by step: the page sends the requests. */
  gate: {
    pending: boolean
    error: string | null
    onApprove: (stepId: string) => void
    onRefuse: (stepId: string, comment: string) => void
  }
  /** The Terminal actions, by step: the page sends the requests. The
   * deliverable preview is read here, for the selected step. */
  actions: Omit<StepActionsProps, 'preview' | 'onDone' | 'onReopen' | 'onTakeOver'> & {
    onDone: (stepId: string) => void
    onReopen: (stepId: string) => void
    onTakeOver: (stepId: string) => void
  }
}

export function WorkflowGraphView({
  graphKey,
  steps,
  selectedStepId,
  onSelectStep,
  gate,
  actions,
}: WorkflowGraphViewProps) {
  const navigate = useNavigate()
  const graph = useMemo(() => workflowToGraph(steps), [steps])
  const laidOut = useStepLayout(graphKey, graph)

  // A `?step=` naming no step of the Workflow shows no panel, as a
  // background click would.
  const selectedRow = steps.find((row) => row.step.id === selectedStepId) ?? null
  // The preview of what "Step done" would take, for a step waiting for the
  // user only. Its queries are refreshed by `live.ts`.
  const preview = useLastReply(
    selectedRow?.session?.source ?? '',
    selectedRow?.waiting_for === 'user' ? (selectedRow.session?.session_id ?? null) : null,
  )

  function handleSelect(stepId: string | null) {
    const row = steps.find((candidate) => candidate.step.id === stepId)
    const terminal = row === undefined ? null : stepClickPath(row)
    if (terminal === null) onSelectStep(stepId)
    else navigate(terminal)
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-1">
      <div className="min-h-0 min-w-0 flex-1">
        {laidOut && (
          <FlowGraph
            graphKey={graphKey}
            nodes={laidOut.nodes}
            edges={laidOut.edges}
            selectedId={selectedRow?.step.id ?? null}
            onSelect={handleSelect}
          />
        )}
      </div>
      {selectedRow && (
        <WorkflowStepPanel
          row={selectedRow}
          gate={{
            pending: gate.pending,
            error: gate.error,
            onApprove: () => gate.onApprove(selectedRow.step.id),
            onRefuse: (comment) => gate.onRefuse(selectedRow.step.id, comment),
          }}
          actions={{
            preview,
            pending: actions.pending,
            error: actions.error,
            onDone: () => actions.onDone(selectedRow.step.id),
            onReopen: () => actions.onReopen(selectedRow.step.id),
            onTakeOver: () => actions.onTakeOver(selectedRow.step.id),
          }}
        />
      )}
    </div>
  )
}
