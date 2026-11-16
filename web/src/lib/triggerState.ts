// What the project page's "Triggers" section says of a trigger's state
// (milestone 10, spec #387, ticket #393): its badge, and which of Arm,
// Re-arm and Disarm its row offers. Also how a kind is written, which the
// Home's "Upcoming triggers" block (spec #433) shares.

import type { TriggerKind } from '../bindings/TriggerKind'
import type { TriggerState } from '../bindings/TriggerState'

/** How a kind is written in a row. */
export const TRIGGER_KINDS: Record<TriggerKind, string> = {
  cron: 'cron',
  workflow_end: 'workflow end',
  command: 'command',
  agent: 'agent',
}

export interface TriggerBadge {
  label: string
  /** Tailwind classes of the badge. */
  style: string
}

const BADGES: Record<TriggerState, TriggerBadge> = {
  unarmed: { label: 'not armed', style: 'bg-neutral-100 text-neutral-600' },
  armed: { label: 'armed', style: 'bg-green-100 text-green-800' },
  needs_review: { label: 'needs review', style: 'bg-amber-100 text-amber-800' },
  invalid: { label: 'invalid', style: 'bg-red-100 text-red-800' },
  removed: { label: 'removed', style: 'bg-neutral-200 text-neutral-700' },
}

export function triggerBadge(state: TriggerState): TriggerBadge {
  return BADGES[state]
}

/** The mark a Last check or a Firing carries when a Manual check made it
 * (spec #449): " · by hand", or nothing. */
export function byHandMark(manual: boolean): string {
  return manual ? ' · by hand' : ''
}

export type TriggerAction = 'arm' | 'rearm' | 'disarm'

/** The actions a row offers. An invalid trigger cannot be armed, and a
 * removed one has no file to arm: neither offers any. */
export function triggerActions(state: TriggerState): TriggerAction[] {
  switch (state) {
    case 'unarmed':
      return ['arm']
    case 'armed':
    case 'needs_review':
      return ['rearm', 'disarm']
    case 'invalid':
    case 'removed':
      return []
  }
}
