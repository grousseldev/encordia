// A Workflow's graph (milestone 6, spec #97): the frozen template's step
// graph, each node with its status, and the side panel of the selected step
// with what the run recorded for it. The caller owns the selection (the
// URL's `?step=` on the Workflow page).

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
}

export function WorkflowGraphView({
  graphKey,
  steps,
  selectedStepId,
  onSelectStep,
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
      {selectedRow && <WorkflowStepPanel row={selectedRow} />}
    </div>
  )
}
