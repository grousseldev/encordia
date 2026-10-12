// What the Usage tab and the Workflow header share to show a Waiting time
// (milestone 7b/7c, ADR 0019): its causes and the figure for what the
// Archive did not record.

import type { WaitingTime } from '../bindings/WaitingTime'

/** The Waiting time's causes, in the order of the Status history's states,
 * then what no interval covers. */
export const WAITING_CAUSES: [keyof WaitingTime, string][] = [
  ['gate_ms', 'Gate'],
  ['user_ms', 'User'],
  ['queue_ms', 'Queue'],
  ['stopped_ms', 'Stopped'],
  ['other_ms', 'Other'],
  ['not_recorded_ms', 'Not recorded'],
]

/** What a figure the Archive did not record shows, never a zero. */
export const NOT_RECORDED = 'not recorded'

/** The whole Waiting time: its causes added up. */
export function waitingMs(waiting: WaitingTime): number {
  return WAITING_CAUSES.reduce((total, [cause]) => total + waiting[cause], 0)
}
