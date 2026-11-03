// The Diff tab of a Step terminal (spec #364, ADR 0039): a switch Step ·
// Branch · Uncommitted over the chosen view. Step is the unit's Step diff,
// as on the Workflow page's step panel, read through the Workflow's routes
// and so shown before the Terminal names a session; Branch and Uncommitted
// are the Directory diff of the current session, without its own switch of
// bases. Only the chosen view is mounted, so only its query runs.

import { useCallback } from 'react'
import type { DirectoryDiffBase } from '../bindings/DirectoryDiffBase'
import type { SessionWorkflow } from '../bindings/SessionWorkflow'
import { fetchSessionBlob, fetchWorkflowBlob } from '../lib/api'
import { selectedBase, useDirectoryDiff } from '../lib/useDirectoryDiff'
import { useStepDiff } from '../lib/useStepDiff'
import type { TerminalDiffChoice } from '../lib/useTerminalDiffChoice'
import { DiffTab } from './DiffTab'
import { DirectoryDiffTab } from './DirectoryDiffTab'

const CHOICES: [TerminalDiffChoice, string][] = [
  ['step', 'Step'],
  ['branch', 'Branch'],
  ['head', 'Uncommitted'],
]

export interface StepTerminalDiffProps {
  source: string
  /** `null` until the Source's state file names a session. */
  sessionId: string | null
  /** The Terminal's step link: the unit of the Step diff. */
  workflow: SessionWorkflow
  choice: TerminalDiffChoice
  onChoose: (choice: TerminalDiffChoice) => void
}

export function StepTerminalDiff({
  source,
  sessionId,
  workflow,
  choice,
  onChoose,
}: StepTerminalDiffProps) {
  if (choice === 'step') return <StepView workflow={workflow} onChoose={onChoose} />
  if (sessionId === null) {
    return (
      <>
        <ChoiceSwitch pressed={choice} onChoose={onChoose} />
        <p className="mt-4 text-neutral-500">Waiting for session…</p>
      </>
    )
  }
  return (
    <DirectoryView source={source} sessionId={sessionId} base={choice} onChoose={onChoose} />
  )
}

function StepView({
  workflow,
  onChoose,
}: {
  workflow: SessionWorkflow
  onChoose: (choice: TerminalDiffChoice) => void
}) {
  const diff = useStepDiff({
    workflowId: workflow.id,
    stepId: workflow.step_id,
    itemId: workflow.item_id,
  })
  const loadBlob = useCallback((sha: string) => fetchWorkflowBlob(workflow.id, sha), [workflow.id])
  return (
    <>
      <ChoiceSwitch pressed="step" onChoose={onChoose} />
      <DiffTab diff={diff} loadBlob={loadBlob} />
    </>
  )
}

function DirectoryView({
  source,
  sessionId,
  base,
  onChoose,
}: {
  source: string
  sessionId: string
  base: DirectoryDiffBase
  onChoose: (choice: TerminalDiffChoice) => void
}) {
  const diff = useDirectoryDiff(source, sessionId, true, base)
  const loadBlob = useCallback(
    (sha: string) => fetchSessionBlob(source, sessionId, sha),
    [source, sessionId],
  )
  // A Branch the server does not offer shows the diff of Uncommitted.
  const pressed = diff.status === 'ready' ? selectedBase(base, diff.diff.available_bases) : base
  return (
    <>
      <ChoiceSwitch pressed={pressed ?? base} onChoose={onChoose} />
      <DirectoryDiffTab
        diff={diff}
        missing="The diff shows once the session is indexed."
        loadBlob={loadBlob}
        showBases={false}
      />
    </>
  )
}

function ChoiceSwitch({
  pressed,
  onChoose,
}: {
  pressed: TerminalDiffChoice
  onChoose: (choice: TerminalDiffChoice) => void
}) {
  return (
    <div className="mt-4 flex gap-1">
      {CHOICES.map(([choice, label]) => (
        <button
          key={choice}
          type="button"
          aria-pressed={choice === pressed}
          onClick={() => onChoose(choice)}
          className={`rounded border px-2 py-0.5 ${
            choice === pressed
              ? 'border-neutral-900 bg-neutral-900 text-white'
              : 'border-neutral-300 hover:bg-neutral-50'
          }`}
        >
          {label}
        </button>
      ))}
    </div>
  )
}
