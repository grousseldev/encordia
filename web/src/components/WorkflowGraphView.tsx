// A Workflow's graph (milestone 6, spec #97): the frozen template's step
// graph, each node with its status, and the side panel of the selected step
// with what the run recorded for it, its gate and its Terminal actions. The
// caller owns the selection (the URL's `?step=` on the Workflow page) and
// the requests. A click on a step whose Terminal runs goes straight to the
// Terminal (spec #109); any other click selects the step. A repeated step
// whose items are frozen is drawn as one node per item (spec #123): the
// click and the selection (`?step=` and `?item=`) then name an item, whose
// Terminal is the step's when it is the current one. The panel's tab
// (Overview, the Session's thread or its Usage) is the caller's too (`?tab=`).

import { useMemo } from 'react'
import { useNavigate } from 'react-router'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { itemNodeId, workflowToGraph } from '../lib/graph'
import { stepClickPath } from '../lib/stepActions'
import type { StepPanelTab } from '../lib/stepPanelTab'
import { useDeliverablePreview } from '../lib/useDeliverablePreview'
import { useMainTimeline } from '../lib/useMainTimeline'
import { useStepLayout } from '../lib/useStepLayout'
import { FlowGraph } from './FlowGraph'
import type { StepActionsProps } from './StepActions'
import { WorkflowStepPanel } from './WorkflowStepPanel'

export interface WorkflowGraphViewProps {
  /** Changes when a different Workflow opens: it remounts (and re-fits) the graph. */
  graphKey: string
  steps: WorkflowStepRow[]
  selectedStepId: string | null
  /** The selected item of the selected step, `null` for the step itself. */
  selectedItemId: string | null
  onSelectStep: (stepId: string | null, itemId: string | null) => void
  /** The panel's tab (the URL's `?tab=` on the Workflow page) and its change. */
  tab: StepPanelTab
  onSelectTab: (tab: StepPanelTab) => void
  /** The gate's decisions, by step: the page sends the requests. */
  gate: {
    pending: boolean
    error: string | null
    onApprove: (stepId: string) => void
    onRefuse: (stepId: string, comment: string) => void
  }
  /** The Terminal actions, by step: the page sends the requests. The
   * deliverable preview is read here, for the selected step. */
  actions: Omit<StepActionsProps, 'preview' | 'onDone' | 'onReopen' | 'onTakeOver' | 'onRetry'> & {
    onDone: (stepId: string) => void
    onReopen: (stepId: string) => void
    onTakeOver: (stepId: string) => void
    onRetry: (stepId: string) => void
  }
}

export function WorkflowGraphView({
  graphKey,
  steps,
  selectedStepId,
  selectedItemId,
  onSelectStep,
  tab,
  onSelectTab,
  gate,
  actions,
}: WorkflowGraphViewProps) {
  const navigate = useNavigate()
  const graph = useMemo(() => workflowToGraph(steps), [steps])
  const laidOut = useStepLayout(graphKey, graph)

  // A `?step=` naming no step of the Workflow shows no panel, as a
  // background click would.
  const selectedRow = steps.find((row) => row.step.id === selectedStepId) ?? null
  // The item of the repeated step the panel shows, if the step has it.
  const selectedItem = selectedRow?.items?.find((item) => item.id === selectedItemId) ?? null
  // Whether the step's gate and actions (its current item's) are on the
  // panel: always for a step, for an item only when it is the current one.
  const acting = selectedItem === null || selectedRow?.current_item === selectedItem.id
  // The preview of what "Step done" would take, for a step (or its current
  // item) waiting for the user only. Its queries are refreshed by `live.ts`.
  const preview = useDeliverablePreview(
    selectedRow?.session?.source ?? '',
    acting && selectedRow?.waiting_for === 'user' ? (selectedRow.session?.session_id ?? null) : null,
  )
  // The Session tab's thread: the main-agent Timeline of the shown step's
  // or item's current session, loaded only while the tab is open. The
  // session on screen is refreshed by `live.ts`, so it follows a run live.
  const shownSession = selectedItem === null ? selectedRow?.session : selectedItem.session
  const timeline = useMainTimeline(
    shownSession?.source ?? '',
    tab === 'session' ? (shownSession?.session_id ?? null) : null,
  )

  // A node is a step, or an item of a repeated step.
  function handleSelect(nodeId: string | null) {
    const node = graph.nodes.find((candidate) => candidate.id === nodeId)
    const stepId = node === undefined ? null : (node.stepId ?? node.id)
    const itemId = node?.itemId ?? null
    const row = steps.find((candidate) => candidate.step.id === stepId)
    const terminal = row === undefined ? null : stepClickPath(row, itemId)
    if (terminal === null) onSelectStep(stepId, itemId)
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
            selectedId={
              selectedRow === null
                ? null
                : selectedItem === null
                  ? selectedRow.step.id
                  : itemNodeId(selectedRow.step.id, selectedItem.id)
            }
            onSelect={handleSelect}
          />
        )}
      </div>
      {selectedRow && (
        <WorkflowStepPanel
          row={selectedRow}
          itemId={selectedItem?.id ?? null}
          tab={tab}
          onSelectTab={onSelectTab}
          timeline={timeline}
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
            onRetry: () => actions.onRetry(selectedRow.step.id),
          }}
        />
      )}
    </div>
  )
}
