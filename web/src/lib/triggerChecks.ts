// The Last check and the Next due time of a trigger, as the lines of its row
// and of its page (spec #407, ticket #420). Times are absolute, in the
// browser's zone, with the date when it is not today; the relative time is
// only for the `title`. Nothing here reads a timer: the lines are true at the
// render, and `trigger-change` renders again.

import type { LastCheck } from '../bindings/LastCheck'
import type { TriggerRow } from '../bindings/TriggerRow'
import { plural } from './format'
import { byHandMark } from './triggerState'

/** One line of the row: its text, and the relative time for its `title`
 * (`undefined` when it has none). */
export interface CheckLine {
  text: string
  title?: string
}

type CheckFields = Pick<TriggerRow, 'last_check' | 'checking_since' | 'next_due' | 'manual_only'>

const TIME: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit' }
const DATE: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' }

/** A time (RFC 3339) in the browser's zone, with its date when it is not on
 * the same local day as `now`. */
export function formatCheckTime(value: string, now: Date): string {
  const at = new Date(value)
  const time = at.toLocaleTimeString([], TIME)
  return at.toDateString() === now.toDateString()
    ? time
    : `${at.toLocaleDateString([], DATE)} ${time}`
}

/** `in 4 min`, `12 min ago`: the distance from `now`, in the coarsest whole
 * unit. */
export function formatRelative(value: string, now: Date): string {
  const seconds = Math.round((new Date(value).getTime() - now.getTime()) / 1000)
  const distance = Math.abs(seconds)
  const span =
    distance < 60
      ? '<1 min'
      : distance < 3600
        ? `${Math.floor(distance / 60)} min`
        : distance < 86400
          ? `${Math.floor(distance / 3600)} h`
          : `${Math.floor(distance / 86400)} d`
  return seconds >= 0 ? `in ${span}` : `${span} ago`
}

function result(check: LastCheck): string {
  const found = check.outcome === 'failed' ? 'failed' : occurrences(check.found ?? 0)
  return `${found}${check.baseline ? ' · baseline' : ''}${byHandMark(check.manual)}`
}

function occurrences(count: number): string {
  return count === 0 ? 'nothing found' : plural(count, 'occurrence')
}

/** "Last check 14:32 · 3 occurrences"; none when the Arming has no finished
 * check. */
export function lastCheckLine(trigger: CheckFields, now: Date): CheckLine | null {
  const check = trigger.last_check
  if (check === null) return null
  return {
    text: `Last check ${formatCheckTime(check.ended_at, now)} · ${result(check)}`,
    title: formatRelative(check.ended_at, now),
  }
}

/** "checking since 15:32"; none when no `command` or `agent` check runs. */
export function checkingSinceLine(trigger: CheckFields, now: Date): CheckLine | null {
  if (trigger.checking_since === null) return null
  return {
    text: `checking since ${formatCheckTime(trigger.checking_since, now)}`,
    title: formatRelative(trigger.checking_since, now),
  }
}

/** "Next 15:32", "Next at once" or "Next after the current check"; "Manual
 * only" for a trigger checked only by hand (spec #449); none when the trigger
 * has no Next due time. */
export function nextDueLine(trigger: CheckFields, now: Date): CheckLine | null {
  if (trigger.manual_only) return { text: 'Manual only' }
  const due = trigger.next_due
  if (due === null) return null
  if (due === 'at_once') return { text: 'Next at once' }
  if (due === 'after_current_check') return { text: 'Next after the current check' }
  return { text: `Next ${formatCheckTime(due.at, now)}`, title: formatRelative(due.at, now) }
}

/** The lines to show, in order: Last check, checking since, Next due time. */
export function checkLines(trigger: CheckFields, now: Date): CheckLine[] {
  return [
    lastCheckLine(trigger, now),
    checkingSinceLine(trigger, now),
    nextDueLine(trigger, now),
  ].filter((line): line is CheckLine => line !== null)
}
