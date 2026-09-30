// A Workflow's graph (milestone 6, spec #97): the frozen template's step
// graph, each node with its status, and the side panel of the selected step
// with what the run recorded for it and, for a `waiting` step, its gate. The
// caller owns the selection (the URL's `?step=` on the Workflow page) and
// the gate's requests.

import { useMemo } from 'react'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { workflowToGraph } from '../lib/graph'
import { useStepLayout } from '../lib/useStepLayout'
import { FlowGraph } from './FlowGraph'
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
}

export function WorkflowGraphView({
  graphKey,
  steps,
  selectedStepId,
  onSelectStep,
  gate,
}: WorkflowGraphViewProps) {
  const graph = useMemo(() => workflowToGraph(steps), [steps])
  const laidOut = useStepLayout(graphKey, graph)

  // A `?step=` naming no step of the Workflow shows no panel, as a
  // background click would.
  const selectedRow = steps.find((row) => row.step.id === selectedStepId) ?? null

  return (
    <div className="flex min-h-0 min-w-0 flex-1">
      <div className="min-h-0 min-w-0 flex-1">
        {laidOut && (
          <FlowGraph
            graphKey={graphKey}
            nodes={laidOut.nodes}
            edges={laidOut.edges}
            selectedId={selectedRow?.step.id ?? null}
            onSelect={onSelectStep}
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
        />
      )}
    </div>
  )
}
