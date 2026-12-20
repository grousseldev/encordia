// The arming dialog (milestone 10, ADR 0042, spec #387, ticket #393), on the
// `Dialog` shell: the per-file diff of what the user accepts (the trigger
// file, the template, the files of its steps' skill directories; a file only
// referred to by the size limit shows its status and a "Load content"
// button), the file's errors (Arm is off while there are any), where its
// Workflows run (the project root, a worktree, or a new Workflow worktree
// from a Start point, the Default branch by default, as the Run box offers)
// and the warning that teammates who arm the same trigger launch their own
// Workflows. The request belongs to the page around it (`ProjectPage`): it
// gets the fingerprint read and the place chosen, and the server's refusal
// comes back as `error`.

import { useState, type FormEvent } from 'react'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import type { TriggerText } from '../bindings/TriggerText'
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
import { DiffFiles, StatusGlyph } from './DiffTab'
import { StartFromSelect } from './StartFromSelect'
import { WorktreeFromLine } from './WorktreeFromLine'

export interface ArmTriggerDialogProps {
  name: string
  /** The project's root: a place to run in. */
  root: string
  worktrees: Worktree[]
  /** What the page has read of the project's repository and Start points. */
  worktreeReads: WorkflowWorktreeReads
  /** The Start ref (`start_from`) of the trigger's template, `null` when it
   * has none: the dialog then offers no place. */
  startFrom?: string | null
  /** The trigger's detail, or why the dialog cannot open. */
  target: ArmTarget
  /** The server's message for the last arm it refused, if any. */
  error: string | null
  /** Fetches one text the detail only refers to (`content_omitted`). */
  loadText: (path: string) => Promise<TriggerText>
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

const FIELD = 'field px-2 py-1 text-sm'

export function ArmTriggerDialog({ name, target, onClose, ...rest }: ArmTriggerDialogProps) {
  const rearm =
    target.state === 'ready' &&
    (target.detail.state === 'armed' || target.detail.state === 'needs_review')
  return (
    <Dialog title={`${rearm ? 'Re-arm' : 'Arm'} ${name}`} widthClass="max-w-3xl" onClose={onClose}>
      {target.state === 'loading' && (
        <p className="px-4 py-3 text-sm text-muted">Loading the trigger…</p>
      )}
      {target.state === 'unavailable' && (
        <p role="alert" className="px-4 py-3 text-sm text-error">
          {target.message}
        </p>
      )}
      {target.state === 'ready' && (
        <ArmForm
          key={target.detail.fingerprint}
          detail={target.detail}
          rearm={rearm}
          onClose={onClose}
          {...rest}
        />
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
  startFrom = null,
  loadText,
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
  const [loaded, setLoaded] = useState<Record<string, TriggerText>>({})
  const [loading, setLoading] = useState<string[]>([])
  const [loadErrors, setLoadErrors] = useState<Record<string, string>>({})
  const texts = detail.texts.map((text) => loaded[text.path] ?? text)
  const omitted = texts.filter((text) => text.content_omitted)
  const files = texts.flatMap((text) =>
    text.diff === null || text.content_omitted ? [] : [text.diff],
  )
  const unchanged = texts.length - files.length - omitted.length

  async function load(path: string) {
    setLoading((paths) => [...paths, path])
    setLoadErrors(({ [path]: _gone, ...others }) => others)
    try {
      const text = await loadText(path)
      setLoaded((all) => ({ ...all, [path]: text }))
    } catch (failure) {
      const message = failure instanceof Error ? failure.message : String(failure)
      setLoadErrors((all) => ({ ...all, [path]: message }))
    } finally {
      setLoading((paths) => paths.filter((one) => one !== path))
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault()
    if (armDisabled(detail, pending)) return
    onSubmit({
      fingerprint: detail.fingerprint,
      place: armingPlace(place, root, choice, startFrom),
      ...(detail.baseline_check ? { includeCurrent } : {}),
    })
  }

  return (
    <form onSubmit={submit}>
      <div className="px-4 py-3">
        {detail.template !== null && (
          <p className="text-sm text-muted">
            {`Launches Workflows of the template ${detail.template}.`}
          </p>
        )}
        {detail.errors.length > 0 && (
          <section className="mt-3">
            <h3 className="font-semibold text-error">
              {`Invalid trigger · ${plural(detail.errors.length, 'error')}`}
            </h3>
            <ul className="mt-2 flex flex-col gap-1">
              {detail.errors.map((problem, index) => (
                <li
                  key={index}
                  className="flex gap-3 rounded border border-error/40 bg-error/10 px-3 py-1 text-sm"
                >
                  <span className="w-16 shrink-0 font-mono text-xs text-error">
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
        <DiffFiles
          files={files}
          empty={omitted.length > 0 ? '' : 'Nothing changed since it was armed.'}
        />
        {omitted.length > 0 && (
          <ul className="mt-2 flex flex-col gap-1">
            {omitted.map((text) => (
              <li
                key={text.path}
                className="flex flex-wrap items-center gap-3 rounded border border-border px-3 py-1"
              >
                {text.diff === null ? (
                  <span className="text-xs text-muted">unchanged</span>
                ) : (
                  <StatusGlyph status={text.diff.status} />
                )}
                <span className="font-mono text-xs">{text.path}</span>
                {text.diff !== null && (
                  <span className="font-mono text-xs">
                    {`+${text.diff.additions} −${text.diff.deletions}`}
                  </span>
                )}
                <button
                  type="button"
                  disabled={loading.includes(text.path)}
                  onClick={() => void load(text.path)}
                  className="rounded border border-border px-2 py-0.5 text-xs hover:bg-surface-2 disabled:opacity-50"
                >
                  Load content
                </button>
                {loadErrors[text.path] !== undefined && (
                  <span role="alert" className="text-xs text-error">
                    {loadErrors[text.path]}
                  </span>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
      <div className="border-t border-border px-4 py-3">
        {unchanged > 0 && files.length > 0 && (
          <p className="mb-3 text-sm text-muted">{`${plural(unchanged, 'file')} unchanged.`}</p>
        )}
        <div className="flex flex-wrap items-end gap-4">
          {startFrom !== null ? (
            <WorktreeFromLine startFrom={startFrom} />
          ) : (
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
          )}
          {startFrom === null && place === NEW_WORKFLOW_WORKTREE && choice.available && (
            <StartFromSelect
              startPoints={choice.startPoints}
              value={choice.from}
              onChange={setChosenFrom}
              className={FIELD}
            />
          )}
        </div>
        {startFrom === null && !choice.available && (
          <p className="mt-2 text-xs text-muted">{`New Workflow worktree: ${choice.reason}`}</p>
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
              <span className="block text-xs text-muted">
                {`Arming consumes what ${detail.kind === 'agent' ? 'the agent finds' : 'the command prints'} now without launching anything, so it never sets off a burst of Workflows. Tick this to launch them instead.`}
              </span>
              {detail.kind === 'agent' && (
                <span className="block text-xs text-warning">
                  The Baseline check of an agent is a paid session: arming starts an agent session at
                  once, and every later check is a paid session too.
                </span>
              )}
            </span>
          </label>
        )}
        <p className="mt-3 text-sm text-warning">
          Teammates who arm the same trigger launch their own Workflows: it runs once per machine
          that armed it.
        </p>
        <div className="mt-3 flex gap-2">
          <button
            type="submit"
            disabled={armDisabled(detail, pending)}
            className="btn-primary px-3 py-1 text-sm disabled:opacity-50"
          >
            {rearm ? 'Re-arm' : 'Arm'}
          </button>
          <button
            type="button"
            onClick={onClose}
            className="rounded border border-border px-3 py-1 text-sm hover:bg-surface-2"
          >
            Cancel
          </button>
        </div>
        {error !== null && (
          <p role="alert" className="mt-2 whitespace-pre-wrap text-sm text-error">
            {error}
          </p>
        )}
      </div>
    </form>
  )
}
