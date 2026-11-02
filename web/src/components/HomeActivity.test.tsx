import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { Activity } from '../bindings/Activity'
import { HomeActivity } from './HomeActivity'

const ACTIVITY: Activity = {
  cost: {
    total: { kind: 'estimated', usd: 12.5, unknown_calls: 2 },
    in_workflow: { kind: 'recorded', usd: 4, unknown_calls: 0 },
    outside: { kind: 'estimated', usd: 8.5, unknown_calls: 2 },
  },
  sessions: {
    total: 9,
    by_source: [
      { source: 'claude-code', sessions: 5 },
      { source: 'omp', sessions: 3 },
      { source: 'opencode', sessions: 1 },
    ],
    in_workflow: 2,
    launched: 3,
    observed: 4,
  },
  top_projects: [],
}

function render(props: Partial<Parameters<typeof HomeActivity>[0]> = {}) {
  return renderToStaticMarkup(
    <HomeActivity
      period="7d"
      onPeriod={() => {}}
      activity={ACTIVITY}
      error={null}
      {...props}
    />,
  )
}

/** The text of a card, found by its label. */
function card(markup: string, title: string): string {
  const section = markup.match(new RegExp(`<section aria-label="${title}".*?</section>`))
  expect(section, `no ${title} card`).not.toBeNull()
  return (section?.[0] ?? '').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ')
}

describe('HomeActivity', () => {
  it('has the Period selector with 7 days pressed by default', () => {
    const markup = render()

    expect(markup).toMatch(/<h2[^>]*>Activity<\/h2>/)
    expect(markup).toMatch(/aria-pressed="true"[^>]*>7 days</)
    expect(markup).toMatch(/aria-pressed="false"[^>]*>30 days</)
  })

  it('presses 30 days for the 30-day Period', () => {
    const markup = render({ period: '30d' })

    expect(markup).toMatch(/aria-pressed="false"[^>]*>7 days</)
    expect(markup).toMatch(/aria-pressed="true"[^>]*>30 days</)
  })

  it('shows the Cost card: the total with its estimated and unknown marks, and the split', () => {
    const text = card(render(), 'Cost')

    expect(text).toContain('~$12.5000 +?')
    expect(text).toContain('LLM calls dated in the period')
    expect(text).toContain('In workflows $4.0000')
    expect(text).toContain('Outside ~$8.5000 +?')
  })

  it('shows the Sessions card: the total, by Source and by kind', () => {
    const text = card(render(), 'Sessions')

    expect(text).toContain('9')
    expect(text).toContain('sessions with an LLM call in the period')
    expect(text).toContain('Claude Code 5')
    expect(text).toContain('oh-my-pi 3')
    expect(text).toContain('OpenCode 1')
    expect(text).toContain('In a workflow 2')
    expect(text).toContain('Launched 3')
    expect(text).toContain('Only observed 4')
  })

  it('says so while the first read is not answered, and when it failed', () => {
    expect(render({ activity: null })).toContain('Reading the activity…')
    expect(render({ activity: null, error: 'boom' })).toContain('Could not load the activity')
  })

  it('shows empty figures for a Period with no session', () => {
    const markup = render({
      activity: {
        cost: {
          total: { kind: 'unknown', usd: null, unknown_calls: 0 },
          in_workflow: { kind: 'unknown', usd: null, unknown_calls: 0 },
          outside: { kind: 'unknown', usd: null, unknown_calls: 0 },
        },
        sessions: { total: 0, by_source: [], in_workflow: 0, launched: 0, observed: 0 },
        top_projects: [],
      },
    })

    expect(card(markup, 'Sessions')).toContain('0')
    expect(card(markup, 'Sessions')).not.toContain('Claude Code')
  })
})
