// The Home's "Subscriptions" block (milestone 4c, spec #353, ticket #359): the
// same gauges as the Subscriptions modal, for the Tracked Sources only, so the
// limits are in sight on arrival. It is absent when no Source is tracked, so
// the Home does not carry an empty block; the switches stay in the modal.

import type { SubscriptionRow } from '../bindings/SubscriptionRow'
import { accountText, formatInstant, rowContent } from '../lib/subscriptions'
import { sourceLabel } from '../lib/terminal'
import { SubscriptionGauges } from './SubscriptionGauges'

export interface HomeSubscriptionsProps {
  rows: SubscriptionRow[]
  /** The instant "today" is judged against; the page's own, `new Date()`. */
  now: Date
}

export function HomeSubscriptions({ rows, now }: HomeSubscriptionsProps) {
  const tracked = rows.filter((row) => row.tracked)
  if (tracked.length === 0) return null
  return (
    <section className="mt-8">
      <h2 className="text-lg font-semibold">Subscriptions</h2>
      <ul className="mt-2 divide-y divide-neutral-200 rounded border border-neutral-200">
        {tracked.map((row) => {
          const content = rowContent(row)
          const account = accountText(row.account)
          return (
            <li key={row.source} className="px-3 py-2">
              <div className="flex flex-wrap items-baseline gap-x-2">
                <h3 className="font-medium">{sourceLabel(row.source)}</h3>
                <span className="rounded bg-neutral-100 px-1.5 text-xs text-neutral-600">
                  {row.channel}
                </span>
                {row.measured_at !== null && (
                  <span className="text-xs text-neutral-500">
                    {`as of ${formatInstant(row.measured_at, now)}`}
                  </span>
                )}
              </div>
              {account !== null && <p className="mt-0.5 text-sm text-neutral-600">{account}</p>}
              {content.kind === 'text' && (
                <p className="mt-2 text-sm text-neutral-600">{content.text}</p>
              )}
              {content.kind === 'limits' && (
                <div className="mt-2 text-sm">
                  <SubscriptionGauges limits={content.limits} now={now} />
                </div>
              )}
            </li>
          )
        })}
      </ul>
    </section>
  )
}
