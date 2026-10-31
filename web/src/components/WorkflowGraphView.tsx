// A Workflow's graph (milestone 6, spec #97): the frozen template's step
// graph, each node with its status, and the side panel of the selected step
// with what the run recorded for it, its gate and its Terminal actions. The
// caller owns the selection (the URL's `?step=` on the Workflow page) and
// the requests. A click on a step whose Terminal runs goes straight to the
// Terminal (spec #109); any other click selects the step. A repeated step
// whose items are frozen is drawn as one node per item (spec #123): the
// click and the selection (`?step=` and `?item=`) then name an item, whose
// own Terminal, gate and actions the panel carries (spec #138). The panel's tab
// (Overview, the Session's thread, its Usage or its Diff) is the caller's too (`?tab=`).

import { useCallback, useMemo } from 'react'
import { useNavigate } from 'react-router'
import type { WorkflowStepRow } from '../bindings/WorkflowStepRow'
import { fetchWorkflowBlob } from '../lib/api'
import { itemNodeId, workflowToGraph } from '../lib/graph'
import { ownUnit, stepClickPath } from '../lib/stepActions'
import type { StepPanelTab } from '../lib/stepPanelTab'
import { useDeliverablePreview } from '../lib/useDeliverablePreview'
import { useMainTimeline } from '../lib/useMainTimeline'
import { useStepDiff } from '../lib/useStepDiff'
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
  /** The Workflow's id: the Diff tab asks the server for its steps' diffs. */
  workflowId: number
  onSelectTab: (tab: StepPanelTab) => void
  /** The gate's decisions, by step and item (`null` for a step that does
   * not repeat): the page sends the requests. */
  gate: {
    pending: boolean
    error: string | null
    onApprove: (stepId: string, itemId: string | null) => void
    onRefuse: (stepId: string, itemId: string | null, comment: string) => void
  }
  /** The Terminal actions, by step and item: the page sends the requests.
   * The deliverable preview is read here, for the selected step or item. */
  actions: Omit<StepActionsProps, 'preview' | 'onDone' | 'onReopen' | 'onTakeOver' | 'onRetry'> & {
    onDone: (stepId: string, itemId: string | null) => void
    onReopen: (stepId: string, itemId: string | null) => void
    onTakeOver: (stepId: string, itemId: string | null) => void
    onRetry: (stepId: string, itemId: string | null) => void
  }
}

export function WorkflowGraphView({
  graphKey,
  steps,
  selectedStepId,
  selectedItemId,
  onSelectStep,
  tab,
  workflowId,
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
  // The step or item whose gate and actions the panel carries: the item's
  // own row, whichever item it is; a repeated step has none of its own.
  const acting = selectedRow === null ? null : ownUnit(selectedRow, selectedItem?.id ?? null)
  // The preview of what "Step done" would take, for a step or item waiting
  // for the user only. Its queries are refreshed by `live.ts`.
  const preview = useDeliverablePreview(
    acting?.session?.source ?? '',
    acting?.waiting_for === 'user' ? (acting.session?.session_id ?? null) : null,
  )
  // The Session tab's thread: the main-agent Timeline of the shown step's
  // or item's current session, loaded only while the tab is open. The
  // session on screen is refreshed by `live.ts`, so it follows a run live.
  const shownSession = acting?.session
  const timeline = useMainTimeline(
    shownSession?.source ?? '',
    tab === 'session' ? (shownSession?.session_id ?? null) : null,
  )
  // The Diff tab's Step diff, loaded only while the tab is open and the
  // shown step or item has a diff of its own. `live.ts` refreshes it.
  const diff = useStepDiff(
    tab === 'diff' && selectedRow !== null && acting !== null
      ? { workflowId, stepId: selectedRow.step.id, itemId: selectedItem?.id ?? null }
      : null,
  )
  // The Markdown preview reads a file by its blob id in the Workflow's
  // directory; the same loader for every step and item (ADR 0033).
  const loadBlob = useCallback((sha: string) => fetchWorkflowBlob(workflowId, sha), [workflowId])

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
          diff={diff}
          loadBlob={loadBlob}
          gate={{
            pending: gate.pending,
            error: gate.error,
            onApprove: () => gate.onApprove(selectedRow.step.id, selectedItem?.id ?? null),
            onRefuse: (comment) => gate.onRefuse(selectedRow.step.id, selectedItem?.id ?? null, comment),
          }}
          actions={{
            preview,
            pending: actions.pending,
            error: actions.error,
            onDone: () => actions.onDone(selectedRow.step.id, selectedItem?.id ?? null),
            onReopen: () => actions.onReopen(selectedRow.step.id, selectedItem?.id ?? null),
            onTakeOver: () => actions.onTakeOver(selectedRow.step.id, selectedItem?.id ?? null),
            onRetry: () => actions.onRetry(selectedRow.step.id, selectedItem?.id ?? null),
          }}
        />
      )}
    </div>
  )
}
