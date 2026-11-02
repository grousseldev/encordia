// The Subscriptions modal (milestone 4c, spec #353, ADRs 0036 to 0038), opened
// from the navigation bar on every page: one row per Source whose
// Subscription `serve` can read, with its account, how it was measured (the
// Measurement channel), when ("as of"), the gauges of its limits and the
// "Track subscription" switch, off by default. Turning on the token channel
// (OpenCode) first asks for a confirmation, which takes the place of the list
// while it is open; cancelling it sends nothing. The modal reads the rows
// with `?refresh=1` when it opens, then follows `subscription-change` through
// `live.ts`: there is no timer here.
// `SubscriptionsDialogView` and `SubscriptionRowView` hold no state, so the
// tests read them directly; `SubscriptionsDialog` wires them to the queries.

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useRef, useState } from 'react'
import type { SourceKind } from '../bindings/SourceKind'
import type { SubscriptionRow } from '../bindings/SubscriptionRow'
import { fetchSubscriptions, setSourceTracked, subscriptionKeys } from '../lib/api'
import {
  accountText,
  formatInstant,
  OPENCODE_TRACKING_CONSENT,
  rowContent,
} from '../lib/subscriptions'
import {
  cancelTracking,
  confirmTracking,
  requestTracking,
  type TrackingStep,
} from '../lib/subscriptionTracking'
import { sourceLabel } from '../lib/terminal'
import { ConfirmDialog } from './ConfirmDialog'
import { Dialog } from './Dialog'
import { SubscriptionGauges } from './SubscriptionGauges'

export interface SubscriptionRowViewProps {
  row: SubscriptionRow
  now: Date
  /** The row's change is being sent: its switch waits. */
  pending: boolean
  onTrack: (tracked: boolean) => void
}

export function SubscriptionRowView({ row, now, pending, onTrack }: SubscriptionRowViewProps) {
  const content = rowContent(row)
  const account = accountText(row.account)
  return (
    <li className="px-4 py-3">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3">
        <div className="flex flex-wrap items-baseline gap-x-2">
          <h3 className="font-medium">{sourceLabel(row.source)}</h3>
          <span className="rounded bg-neutral-100 px-1.5 text-xs text-neutral-600">
            {row.channel}
          </span>
          {row.tracked && row.measured_at !== null && (
            <span className="text-xs text-neutral-500">
              {`as of ${formatInstant(row.measured_at, now)}`}
            </span>
          )}
        </div>
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            role="switch"
            checked={row.tracked}
            disabled={pending}
            onChange={(event) => onTrack(event.target.checked)}
          />
          Track subscription
        </label>
      </div>
      {row.tracked && account !== null && (
        <p className="mt-0.5 text-sm text-neutral-600">{account}</p>
      )}
      {content.kind === 'text' && <p className="mt-2 text-sm text-neutral-600">{content.text}</p>}
      {content.kind === 'limits' && (
        <div className="mt-2 text-sm">
          <SubscriptionGauges limits={content.limits} now={now} />
        </div>
      )}
    </li>
  )
}

export interface SubscriptionsDialogViewProps {
  /** `null` until they are read. */
  rows: SubscriptionRow[] | null
  /** Why the rows could not be read, if they could not. */
  error: string | null
  now: Date
  /** The Source whose confirmation is open, if any. */
  confirming: SourceKind | null
  /** The Source whose change is being sent, if any. */
  pendingSource: SourceKind | null
  /** Why the last change was refused or failed. */
  requestError: string | null
  onTrack: (row: SubscriptionRow, tracked: boolean) => void
  onConfirm: () => void
  onCancel: () => void
  onClose: () => void
}

export function SubscriptionsDialogView({
  rows,
  error,
  now,
  confirming,
  pendingSource,
  requestError,
  onTrack,
  onConfirm,
  onCancel,
  onClose,
}: SubscriptionsDialogViewProps) {
  if (confirming !== null) {
    const name = sourceLabel(confirming)
    return (
      <ConfirmDialog
        title={`Track ${name}'s subscription?`}
        message={`vibetrace ${OPENCODE_TRACKING_CONSENT}.`}
        confirmLabel={`Track ${name}`}
        dismissLabel="Cancel"
        pendingLabel="Tracking…"
        tone="default"
        pending={pendingSource === confirming}
        error={requestError}
        onConfirm={onConfirm}
        onDismiss={onCancel}
      />
    )
  }
  return (
    <Dialog title="Subscriptions" onClose={onClose} widthClass="max-w-2xl">
      <div className="max-h-[60vh] overflow-auto py-2">
        {rows === null && error === null && (
          <p className="px-4 py-2 text-sm text-neutral-500">Loading subscriptions…</p>
        )}
        {rows === null && error !== null && (
          <p role="alert" className="px-4 py-2 text-sm text-red-600">
            Could not load the subscriptions. Retrying…
          </p>
        )}
        {rows !== null && rows.length === 0 && (
          <p className="px-4 py-2 text-sm text-neutral-500">
            No source with a Subscription to read is indexed by this serve.
          </p>
        )}
        {rows !== null && rows.length > 0 && (
          <ul className="divide-y divide-neutral-200">
            {rows.map((row) => (
              <SubscriptionRowView
                key={row.source}
                row={row}
                now={now}
                pending={pendingSource === row.source}
                onTrack={(tracked) => onTrack(row, tracked)}
              />
            ))}
          </ul>
        )}
        {requestError !== null && (
          <p role="alert" className="px-4 py-2 text-sm text-red-600">
            {requestError}
          </p>
        )}
      </div>
      <div className="flex justify-end px-4 pb-3 text-sm">
        <button
          type="button"
          onClick={onClose}
          className="rounded border border-neutral-300 px-3 py-1 hover:bg-neutral-50"
        >
          Close
        </button>
      </div>
    </Dialog>
  )
}

export function SubscriptionsDialog({ onClose }: { onClose: () => void }) {
  const queryClient = useQueryClient()
  // Only the read made when the modal opens asks for a new measurement: a
  // later read, after a `subscription-change`, must not ask again, or a
  // failing measurement would keep asking for itself.
  const refreshOnOpen = useRef(true)
  const subscriptions = useQuery({
    queryKey: subscriptionKeys.list(),
    queryFn: () => {
      const refresh = refreshOnOpen.current
      refreshOnOpen.current = false
      return fetchSubscriptions(refresh)
    },
  })
  const [confirming, setConfirming] = useState<SourceKind | null>(null)
  const track = useMutation({
    mutationFn: (change: { source: SourceKind; tracked: boolean }) =>
      setSourceTracked(change.source, change.tracked),
    onSuccess: (row) =>
      queryClient.setQueryData<SubscriptionRow[]>(subscriptionKeys.list(), (rows) =>
        rows?.map((candidate) => (candidate.source === row.source ? row : candidate)),
      ),
  })

  function apply(step: TrackingStep) {
    if (step.send === null) {
      setConfirming(step.confirming)
      track.reset()
      return
    }
    track.mutate(step.send, { onSuccess: () => setConfirming(null) })
  }

  return (
    <SubscriptionsDialogView
      rows={subscriptions.data ?? null}
      error={subscriptions.error === null ? null : subscriptions.error.message}
      now={new Date()}
      confirming={confirming}
      pendingSource={track.isPending ? track.variables.source : null}
      requestError={track.isError ? 'The change failed. Try again.' : null}
      onTrack={(row, tracked) => apply(requestTracking(row, tracked))}
      onConfirm={() => {
        if (confirming !== null) apply(confirmTracking(confirming))
      }}
      onCancel={() => apply(cancelTracking())}
      onClose={onClose}
    />
  )
}
