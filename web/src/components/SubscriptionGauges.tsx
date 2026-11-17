// The gauges of a Subscription's limits (milestone 4c, spec #353), shared by
// the Subscriptions dialog and the Home's block: one thin bar per limit, in
// the manner of the "Context window" gauge (`ContextGauge`) and coloured by
// the same thirds, here of the fraction used. A window shows its percentage,
// a spend its amount over its limit, and both the time they reset when the
// data gives one. A limit reset since the measurement is greyed out, with no
// figure: the number it had no longer holds. The figures and texts come from
// `limitGauge`; times are in the browser's time zone.

import type { SubscriptionLimit } from '../bindings/SubscriptionLimit'
import { GAUGE_BAR_CLASS, GAUGE_TEXT_CLASS } from '../lib/gaugeColors'
import { limitGauge } from '../lib/subscriptions'

export interface SubscriptionGaugesProps {
  limits: SubscriptionLimit[]
  /** The instant "today" is judged against; the page's own, `new Date()`. */
  now: Date
}

export function SubscriptionGauges({ limits, now }: SubscriptionGaugesProps) {
  return (
    <ul className="space-y-2">
      {limits.map((limit) => {
        const gauge = limitGauge(limit, now)
        return (
          <li
            key={limit.id}
            data-faded={gauge.faded}
            className={gauge.faded ? 'text-muted' : undefined}
          >
            <div className="flex flex-wrap items-baseline justify-between gap-x-2">
              <span className={gauge.faded ? undefined : 'text-muted'}>{gauge.label}</span>
              {gauge.figure !== null && (
                <span
                  className={
                    gauge.level === null
                      ? 'font-display'
                      : `font-display ${GAUGE_TEXT_CLASS[gauge.level]}`
                  }
                >
                  {gauge.figure}
                </span>
              )}
            </div>
            <div className="mt-1 h-1 overflow-hidden rounded bg-surface-2">
              {gauge.level !== null && (
                <div
                  className={`h-full ${GAUGE_BAR_CLASS[gauge.level]}`}
                  style={{ width: `${gauge.fill}%` }}
                />
              )}
            </div>
            {gauge.note !== null && <p className="mt-0.5 text-xs">{gauge.note}</p>}
          </li>
        )
      })}
    </ul>
  )
}
