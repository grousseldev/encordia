// The arming dialog (milestone 10, ADR 0042, spec #387, ticket #393), on the
// `Dialog` shell: the per-file diff of what the user accepts (the trigger
// file, the template, the `SKILL.md` of its steps), the file's errors (Arm
// is off while there are any), where its Workflows run (the project root, a
// worktree, or a new Workflow worktree from a Start point, the Default
// branch by default, as the Run box offers) and the warning that teammates
// who arm the same trigger launch their own Workflows. The request
// belongs to the page around it (`ProjectPage`): it gets the fingerprint
// read and the place chosen, and the server's refusal comes back as `error`.

import { useState, type FormEvent } from 'react'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { Worktree } from '../bindings/Worktree'
import { plural } from '../lib/format'
import {
  armDisabled,
  armingPlace,
  type ArmTarget,
} from '../lib/triggerArming'
import type { WorkflowPlace } from '../lib/api'
import {
  NEW_WORKFLOW_WORKTREE,
  workflowWorktreeChoice,
  type WorkflowWorktreeReads,
} from '../lib/workflowWorktree'
import { CwdSelect } from './CwdSelect'
import { Dialog } from './Dialog'
import { DiffFiles } from './DiffTab'
import { StartFromSelect } from './StartFromSelect'

export interface ArmTriggerDialogProps {
  name: string
  /** The project's root: a place to run in. */
  root: string
  worktrees: Worktree[]
  /** What the page has read of the project's repository and Start points. */
  worktreeReads: WorkflowWorktreeReads
  /** The trigger's detail, or why the dialog cannot open. */
  target: ArmTarget
  /** The server's message for the last arm it refused, if any. */
  error: string | null
  /** An arm request is on its way. */
  pending: boolean
  onSubmit: (request: {
    fingerprint: string
    place: WorkflowPlace
    /** Present when the trigger has a Baseline check: whether the current
     * Occurrences launch Workflows too. */
    includeCurrent?: boolean
  }) => void
  onClose: () => void
}

const FIELD = 'rounded border border-neutral-300 px-2 py-1 text-sm'

export function ArmTriggerDialog({ name, target, onClose, ...rest }: ArmTriggerDialogProps) {
  const rearm =
    target.state === 'ready' &&
    (target.detail.state === 'armed' || target.detail.state === 'needs_review')
  return (
    <Dialog title={`${rearm ? 'Re-arm' : 'Arm'} ${name}`} widthClass="max-w-3xl" onClose={onClose}>
      {target.state === 'loading' && (
        <p className="px-4 py-3 text-sm text-neutral-500">Loading the trigger…</p>
      )}
      {target.state === 'unavailable' && (
        <p role="alert" className="px-4 py-3 text-sm text-red-600">
          {target.message}
        </p>
      )}
      {target.state === 'ready' && (
        <ArmForm detail={target.detail} rearm={rearm} onClose={onClose} {...rest} />
      )}
    </Dialog>
  )
}

function ArmForm({
  detail,
  rearm,
  root,
  worktrees,
  worktreeReads,
  error,
  pending,
  onSubmit,
  onClose,
}: Omit<ArmTriggerDialogProps, 'name' | 'target'> & { detail: TriggerDetail; rearm: boolean }) {
  const [cwd, setCwd] = useState(NEW_WORKFLOW_WORKTREE)
  const [chosenFrom, setChosenFrom] = useState<string | null>(null)
  const [includeCurrent, setIncludeCurrent] = useState(false)

  const choice = workflowWorktreeChoice(worktreeReads, chosenFrom)
  // A choice that became unavailable (a refetch) is no longer the one made.
  const place = cwd === NEW_WORKFLOW_WORKTREE && !choice.available ? root : cwd
  const files = detail.texts.flatMap((text) => (text.diff === null ? [] : [text.diff]))
  const unchanged = detail.texts.length - files.length

  function submit(event: FormEvent) {
    event.preventDefault()
    if (armDisabled(detail, pending)) return
    onSubmit({
      fingerprint: detail.fingerprint,
      place: armingPlace(place, root, choice),
      ...(detail.baseline_check ? { includeCurrent } : {}),
    })
  }

  return (
    <form onSubmit={submit}>
      <div className="px-4 py-3">
        {detail.template !== null && (
          <p className="text-sm text-neutral-600">
            {`Launches Workflows of the template ${detail.template}.`}
          </p>
        )}
        {detail.errors.length > 0 && (
          <section className="mt-3">
            <h3 className="font-semibold text-red-700">
              {`Invalid trigger · ${plural(detail.errors.length, 'error')}`}
            </h3>
            <ul className="mt-2 flex flex-col gap-1">
              {detail.errors.map((problem, index) => (
                <li
                  key={index}
                  className="flex gap-3 rounded border border-red-200 bg-red-50 px-3 py-1 text-sm"
                >
                  <span className="w-16 shrink-0 font-mono text-xs text-red-700">
                    {problem.line === null ? '' : `line ${problem.line}`}
                  </span>
                  <span className="whitespace-pre-wrap">{problem.message}</span>
                </li>
              ))}
            </ul>
          </section>
        )}
        <h3 className="mt-3 text-sm font-semibold">Files you accept</h3>
      </div>
      <div className="max-h-[45vh] overflow-y-auto px-4 pb-3 text-sm">
        <DiffFiles files={files} empty="Nothing changed since it was armed." />
      </div>
      <div className="border-t border-neutral-200 px-4 py-3">
        {unchanged > 0 && files.length > 0 && (
          <p className="mb-3 text-sm text-neutral-500">{`${plural(unchanged, 'file')} unchanged.`}</p>
        )}
        <div className="flex flex-wrap items-end gap-4">
          <label className="flex flex-col gap-1 text-sm">
            Working directory
            <CwdSelect
              root={root}
              worktrees={worktrees}
              value={place}
              onChange={setCwd}
              className={FIELD}
            >
              <option value={NEW_WORKFLOW_WORKTREE} disabled={!choice.available}>
                {choice.available ? 'New Workflow worktree' : 'New Workflow worktree (unavailable)'}
              </option>
            </CwdSelect>
          </label>
          {place === NEW_WORKFLOW_WORKTREE && choice.available && (
            <StartFromSelect
              startPoints={choice.startPoints}
              value={choice.from}
              onChange={setChosenFrom}
              className={FIELD}
            />
          )}
        </div>
        {!choice.available && (
          <p className="mt-2 text-xs text-neutral-500">{`New Workflow worktree: ${choice.reason}`}</p>
        )}
        {detail.baseline_check && (
          <label className="mt-4 flex items-start gap-2 text-sm">
            <input
              type="checkbox"
              checked={includeCurrent}
              onChange={(event) => setIncludeCurrent(event.target.checked)}
              className="mt-1"
            />
            <span>
              Include current occurrences
              <span className="block text-xs text-neutral-500">
                {`Arming consumes what ${detail.kind === 'agent' ? 'the agent finds' : 'the command prints'} now without launching anything, so it never sets off a burst of Workflows. Tick this to launch them instead.`}
              </span>
              {detail.kind === 'agent' && (
                <span className="block text-xs text-amber-800">
                  The Baseline check of an agent is a paid session: arming starts an agent session at
                  once, and every later check is a paid session too.
                </span>
              )}
            </span>
          </label>
        )}
        <p className="mt-3 text-sm text-amber-800">
          Teammates who arm the same trigger launch their own Workflows: it runs once per machine
          that armed it.
        </p>
        <div className="mt-3 flex gap-2">
          <button
            type="submit"
            disabled={armDisabled(detail, pending)}
            className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50 disabled:opacity-50"
          >
            {rearm ? 'Re-arm' : 'Arm'}
          </button>
          <button
            type="button"
            onClick={onClose}
            className="rounded border border-neutral-300 px-3 py-1 text-sm hover:bg-neutral-50"
          >
            Cancel
          </button>
        </div>
        {error !== null && (
          <p role="alert" className="mt-2 whitespace-pre-wrap text-sm text-red-600">
            {error}
          </p>
        )}
      </div>
    </form>
  )
}
