// The "Track subscription" switch's rule (milestone 4c, spec #353, ADR
// 0036): turning a Source off, or turning on the one whose Subscription is
// read from its cache (Claude Code), is sent at once; turning on the one that
// sends its access token to the provider (OpenCode, the token channel) is
// first confirmed, and cancelling the confirmation sends nothing.

import type { SourceKind } from '../bindings/SourceKind'
import type { SubscriptionRow } from '../bindings/SubscriptionRow'

/** What a click on the switch, or on a confirmation button, leads to. */
export interface TrackingStep {
  /** The Source whose confirmation is open, if any. */
  confirming: SourceKind | null
  /** The `PUT` to send now, if any. */
  send: { source: SourceKind; tracked: boolean } | null
}

/** The switch of `row` was set to `tracked`. */
export function requestTracking(row: SubscriptionRow, tracked: boolean): TrackingStep {
  if (tracked && row.channel === 'token') return { confirming: row.source, send: null }
  return { confirming: null, send: { source: row.source, tracked } }
}

/** The user confirmed tracking `source`. */
export function confirmTracking(source: SourceKind): TrackingStep {
  return { confirming: null, send: { source, tracked: true } }
}

/** The user cancelled the confirmation: nothing changes. */
export function cancelTracking(): TrackingStep {
  return { confirming: null, send: null }
}
