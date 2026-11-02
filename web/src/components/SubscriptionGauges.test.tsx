import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { SubscriptionLimit } from '../bindings/SubscriptionLimit'
import { subscriptionLimit } from '../test-data'
import { SubscriptionGauges } from './SubscriptionGauges'

const NOW = new Date(2026, 9, 30, 10, 0)

function render(limits: SubscriptionLimit[]) {
  return renderToStaticMarkup(<SubscriptionGauges limits={limits} now={NOW} />)
}

/** The `<li>` of the limit labelled `label`. */
function item(markup: string, label: string): string {
  const match = markup.match(new RegExp(`<li[^>]*>(?:(?!</li>).)*${label}(?:(?!</li>).)*</li>`))
  if (match === null) throw new Error(`no gauge "${label}" in ${markup}`)
  return match[0]
}

const SPEND: SubscriptionLimit = subscriptionLimit({
  id: 'extra_usage',
  label: 'Monthly spend',
  kind: 'spend',
  used_fraction: null,
  resets_at: null,
  used_amount: 352.63,
  limit_amount: 400,
  currency: 'USD',
})

describe('SubscriptionGauges', () => {
  it('draws one gauge per limit, in order', () => {
    const markup = render([
      subscriptionLimit(),
      subscriptionLimit({ id: 'seven_day', label: 'Weekly', used_fraction: 0.5 }),
    ])

    expect(markup.match(/<li/g)).toHaveLength(2)
    expect(markup.indexOf('5-hour window')).toBeLessThan(markup.indexOf('Weekly'))
  })

  it('shows a window as a percentage, a bar of that width in the green third, and its reset time', () => {
    const markup = item(
      render([subscriptionLimit({ used_fraction: 0.25, resets_at: new Date(2026, 9, 30, 14, 30).toISOString() })]),
      '5-hour window',
    )

    expect(markup).toContain('25%')
    expect(markup).toMatch(/class="[^"]*bg-\(--success\)[^"]*" style="width:25%"/)
    expect(markup).toContain('resets 14:30')
  })

  it.each([
    [0.5, 'warning'],
    [0.9, 'error'],
  ])('colours a window used at %s with the %s colour of the Context window gauge', (used, level) => {
    const markup = item(render([subscriptionLimit({ used_fraction: used })]), '5-hour window')

    expect(markup).toContain(`bg-(--${level})`)
    expect(markup).toContain(`text-(--${level})`)
  })

  it('shows a spend as an amount over its limit in its currency, with no reset time when it has none', () => {
    const markup = item(render([SPEND]), 'Monthly spend')

    expect(markup).toContain('$352.63 / $400.00')
    expect(markup).not.toContain('resets')
    expect(markup).toContain('bg-(--error)')
  })

  it('greys out a limit reset since the measurement: no figure, no filled bar, and why', () => {
    const markup = item(
      render([
        subscriptionLimit({
          state: 'reset_since',
          used_fraction: null,
          resets_at: new Date(2026, 9, 30, 8, 15).toISOString(),
        }),
      ]),
      '5-hour window',
    )

    expect(markup).toContain('reset since 08:15, no newer measurement')
    expect(markup).toContain('data-faded="true"')
    expect(markup).not.toContain('%')
    expect(markup).not.toMatch(/bg-\(--(success|warning|error)\)/)
    expect(markup).not.toContain('style=')
  })

  it('does not grey out a current limit', () => {
    expect(render([subscriptionLimit()])).toContain('data-faded="false"')
  })
})
