import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { subscriptionLimit, subscriptionRow } from '../test-data'
import type { SubscriptionRow } from '../bindings/SubscriptionRow'
import { HomeSubscriptions } from './HomeSubscriptions'

const NOW = new Date(2026, 9, 30, 10, 0)

function local(hour: number, minute: number): string {
  return new Date(2026, 9, 30, hour, minute).toISOString()
}

function render(rows: SubscriptionRow[]) {
  return renderToStaticMarkup(<HomeSubscriptions rows={rows} now={NOW} />)
}

/** The block's `<li>` of the Source named `label`, as text. */
function sourceText(markup: string, label: string): string {
  const item = markup.match(new RegExp(`<li[^>]*>(?:(?!</li>).)*${label}.*?</li>`))
  expect(item, `no row for ${label}`).not.toBeNull()
  return (item?.[0] ?? '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ')
}

describe('HomeSubscriptions', () => {
  it('is absent when no Source is tracked', () => {
    expect(render([])).toBe('')
    expect(
      render([
        subscriptionRow({ tracked: false }),
        subscriptionRow({ source: 'opencode', channel: 'token', tracked: false }),
      ]),
    ).toBe('')
  })

  it('titles the block and shows the gauges of a Tracked Source', () => {
    const markup = render([subscriptionRow({ measured_at: local(9, 41) })])

    expect(markup).toMatch(/<h2[^>]*>Subscriptions<\/h2>/)
    const text = sourceText(markup, 'Claude Code')
    expect(text).toContain('dev@example.com · Example Org · claude_max')
    expect(text).toContain('as of 09:41')
    expect(text).toContain('5-hour window')
    expect(text).toContain('25%')
  })

  it('shows only the Tracked Sources', () => {
    const markup = render([
      subscriptionRow(),
      subscriptionRow({ source: 'opencode', channel: 'token', tracked: false }),
    ])

    expect(markup).toContain('Claude Code')
    expect(markup).not.toContain('OpenCode')
    expect(markup).not.toContain('Track subscription')
  })

  it('shows the reason of an unavailable Source instead of 0 %', () => {
    const markup = render([
      subscriptionRow({ limits: [], unavailable: { kind: 'no_cache' } }),
    ])

    expect(markup).toContain('unknown: Claude Code has not cached a measurement yet')
    expect(markup).not.toContain('%')
  })

  it('says a tracked Source is being measured, and shows no "as of"', () => {
    const markup = render([subscriptionRow({ account: null, measured_at: null, limits: [] })])

    expect(markup).toContain('measuring…')
    expect(markup).not.toContain('as of')
  })

  it('says a measurement with no recognised limit reports none', () => {
    expect(render([subscriptionRow({ limits: [] })])).toContain(
      'no limit reported for this account',
    )
  })

  it('greys out a limit reset since the measurement', () => {
    const markup = render([
      subscriptionRow({ limits: [subscriptionLimit({ state: 'reset_since' })] }),
    ])

    expect(markup).toContain('data-faded="true"')
    expect(markup).toContain('reset since')
  })
})
