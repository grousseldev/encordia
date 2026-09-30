// A valid template's step graph (milestone 5, spec #87) with its side panel:
// laid out like the Agent graph (same layout module and graph component),
// the panel shown once a step is selected. The caller owns the selection
// (the URL's `?step=` on the template page).

import { useMemo } from 'react'
import type { Step } from '../bindings/Step'
import { templateToGraph } from '../lib/graph'
import { useStepLayout } from '../lib/useStepLayout'
import { FlowGraph } from './FlowGraph'
import { StepPanel } from './StepPanel'

export interface TemplateGraphViewProps {
  /** Changes when a different template opens: it remounts (and re-fits) the graph. */
  graphKey: string
  steps: Step[]
  selectedStepId: string | null
  onSelectStep: (stepId: string | null) => void
}

export function TemplateGraphView({
  graphKey,
  steps,
  selectedStepId,
  onSelectStep,
}: TemplateGraphViewProps) {
  const graph = useMemo(() => templateToGraph(steps), [steps])
  const laidOut = useStepLayout(graphKey, graph)

  // A `?step=` naming no step of the template shows no panel, as a
  // background click would.
  const selectedStep = steps.find((step) => step.id === selectedStepId) ?? null

  return (
    <div className="flex min-h-0 min-w-0 flex-1">
      <div className="min-h-0 min-w-0 flex-1">
        {laidOut && (
          <FlowGraph
            graphKey={graphKey}
            nodes={laidOut.nodes}
            edges={laidOut.edges}
            selectedId={selectedStep?.id ?? null}
            onSelect={onSelectStep}
          />
        )}
      </div>
      {selectedStep && <StepPanel step={selectedStep} />}
    </div>
  )
}
