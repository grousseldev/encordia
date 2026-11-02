// The gauges of a Subscription's limits (milestone 4c, spec #353), shared by
// the Subscriptions dialog and the Home's block: one thin bar per limit, in
// the manner of the "Context window" gauge (`ContextGauge`) and coloured by
// the same thirds, here of the fraction used. A window shows its percentage,
// a spend its amount over its limit, and both the time they reset when the
// data gives one. A limit reset since the measurement is greyed out, with no
// figure: the number it had no longer holds. The figures and texts come from
// `limitReading`; times are in the browser's time zone.

import type { SubscriptionLimit } from '../bindings/SubscriptionLimit'
import { BAR, TEXT } from '../lib/gaugeColors'
import { limitReading } from '../lib/subscriptions'

export interface SubscriptionGaugesProps {
  limits: SubscriptionLimit[]
  /** The instant "today" is judged against; the page's own, `new Date()`. */
  now: Date
}

export function SubscriptionGauges({ limits, now }: SubscriptionGaugesProps) {
  return (
    <ul className="space-y-2">
      {limits.map((limit) => {
        const reading = limitReading(limit, now)
        return (
          <li
            key={limit.id}
            data-faded={reading.faded}
            className={reading.faded ? 'text-neutral-400' : undefined}
          >
            <div className="flex flex-wrap items-baseline justify-between gap-x-2">
              <span className={reading.faded ? undefined : 'text-neutral-500'}>{reading.label}</span>
              {reading.figure !== null && (
                <span className={reading.level === null ? undefined : TEXT[reading.level]}>
                  {reading.figure}
                </span>
              )}
            </div>
            <div className="mt-1 h-1 overflow-hidden rounded bg-neutral-200">
              {reading.level !== null && (
                <div
                  className={`h-full ${BAR[reading.level]}`}
                  style={{ width: `${reading.fill}%` }}
                />
              )}
            </div>
            {reading.note !== null && <p className="mt-0.5 text-xs">{reading.note}</p>}
          </li>
        )
      })}
    </ul>
  )
}
