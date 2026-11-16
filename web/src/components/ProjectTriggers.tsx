// The project page's "Triggers" section (milestone 10, spec #387, ticket
// #393): one row per trigger file of the project's repository, with its
// kind, target template, state badge and its latest check failure while
// the Last check failed; an invalid trigger lists its errors. Arm, Re-arm
// and Disarm are the row's actions (`triggerActions`): an invalid or
// removed trigger offers none. The list and the requests belong to the page around it
// (`ProjectPage`); `null` is a list not loaded yet. The section also holds
// the "Pause all triggers" switch (ticket #397): the Trigger pause is global,
// so the switch is there even when the project has no trigger. Each name
// links to the trigger's page (ticket #398). An armed trigger with something
// to check offers "Check now" (`CheckNowButton`, spec #449).

import { Link } from 'react-router'
import type { TriggerPause } from '../bindings/TriggerPause'
import type { TriggerRow } from '../bindings/TriggerRow'
import { formatTimestamp, triggerPath } from '../lib/format'
import { TRIGGER_KINDS, triggerActions, triggerBadge, type TriggerAction } from '../lib/triggerState'
import { CheckNowButton } from './CheckNowButton'
import { TriggerCheckLines } from './TriggerCheckLines'

/** The Trigger pause and its switch, owned by the page. */
export interface TriggerPauseControl {
  /** The pause as read, `null` until it is. */
  state: TriggerPause | null
  /** Why the last change failed, if it did. */
  error: string | null
  /** A change is on its way. */
  busy: boolean
  /** Turns the pause on (`true`) or off (`false`). */
  onSet: (paused: boolean) => void
}

export interface ProjectTriggersProps {
  /** The project's id: each name links to the trigger's page. */
  projectId: number
  /** The project's triggers in name order, `null` while they load. */
  triggers: TriggerRow[] | null
  /** Why the list could not be read, if it could not. */
  error: string | null
  /** Why the last Disarm failed, if it did. */
  actionError: string | null
  /** A Disarm is on its way. */
  busy: boolean
  pause: TriggerPauseControl
  /** Opens the arming dialog (Arm and Re-arm). */
  onArm: (name: string) => void
  onDisarm: (name: string) => void
}

const LABELS: Record<TriggerAction, string> = {
  arm: 'Arm',
  rearm: 'Re-arm',
  disarm: 'Disarm',
}

export function ProjectTriggers(props: ProjectTriggersProps) {
  return (
    <section className="mt-6">
      <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1">
        <h2 className="text-lg font-semibold">Triggers</h2>
        <PauseSwitch {...props.pause} />
      </div>
      <TriggerList {...props} />
    </section>
  )
}

function PauseSwitch({ state, error, busy, onSet }: TriggerPauseControl) {
  const paused = state?.paused ?? false
  return (
    <>
      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          role="switch"
          checked={paused}
          disabled={state === null || busy}
          onChange={() => onSet(!paused)}
        />
        Pause all triggers
      </label>
      {state?.paused && state.since !== null && (
        <span className="text-sm text-amber-700">{`Paused since ${formatTimestamp(state.since)}`}</span>
      )}
      {error !== null && (
        <p role="alert" className="w-full text-sm text-red-600">
          {error}
        </p>
      )}
    </>
  )
}

function TriggerList({
  projectId,
  triggers,
  error,
  actionError,
  busy,
  onArm,
  onDisarm,
}: ProjectTriggersProps) {
  if (triggers === null) {
    return error === null ? (
      <p className="mt-2 text-sm text-neutral-500">Loading triggers…</p>
    ) : (
      <p role="alert" className="mt-2 text-sm text-red-600">
        {error}
      </p>
    )
  }
  if (triggers.length === 0) {
    return (
      <p className="mt-2 text-sm text-neutral-500">
        No trigger in this project. Triggers go in{' '}
        <code className="font-mono">.vibetrace/triggers/&lt;name&gt;.yaml</code>.
      </p>
    )
  }
  return (
    <>
      <ul className="mt-2 text-sm">
        {triggers.map((trigger) => {
          const badge = triggerBadge(trigger.state)
          return (
            <li key={trigger.name} className="border-b border-neutral-100 py-2">
              <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1">
                <Link
                  to={triggerPath(projectId, trigger.name)}
                  className="font-medium underline"
                >
                  {trigger.name}
                </Link>
                <span className="text-neutral-500">
                  {trigger.kind === null ? '' : TRIGGER_KINDS[trigger.kind]}
                </span>
                {trigger.template !== null && (
                  <span className="text-neutral-600">{trigger.template}</span>
                )}
                <span className={`rounded px-1.5 py-0.5 text-[11px] font-medium ${badge.style}`}>
                  {badge.label}
                </span>
                <span className="ml-auto flex flex-wrap gap-2">
                  <CheckNowButton projectId={projectId} trigger={trigger} />
                  {triggerActions(trigger.state).map((action) => (
                    <button
                      key={action}
                      type="button"
                      disabled={busy}
                      onClick={() => (action === 'disarm' ? onDisarm(trigger.name) : onArm(trigger.name))}
                      className="rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50 disabled:opacity-50"
                    >
                      {LABELS[action]}
                    </button>
                  ))}
                </span>
              </div>
              {trigger.description !== null && (
                <p className="mt-1 text-neutral-600">{trigger.description}</p>
              )}
              <TriggerCheckLines trigger={trigger} className="mt-1 flex flex-wrap gap-x-6 text-neutral-600" />
              {trigger.last_check?.outcome === 'failed' && trigger.latest_failure !== null && (
                <p className="mt-1 text-red-700">
                  {`Check failed ${formatTimestamp(trigger.latest_failure.at)}: ${trigger.latest_failure.reason}`}
                </p>
              )}
              {trigger.errors.length > 0 && (
                <ul className="mt-2 flex flex-col gap-1">
                  {trigger.errors.map((problem, index) => (
                    <li
                      key={index}
                      className="flex gap-3 rounded border border-red-200 bg-red-50 px-3 py-1"
                    >
                      <span className="w-16 shrink-0 font-mono text-xs text-red-700">
                        {problem.line === null ? '' : `line ${problem.line}`}
                      </span>
                      <span className="whitespace-pre-wrap">{problem.message}</span>
                    </li>
                  ))}
                </ul>
              )}
            </li>
          )
        })}
      </ul>
      {actionError !== null && (
        <p role="alert" className="mt-2 text-sm text-red-600">
          {actionError}
        </p>
      )}
    </>
  )
}
