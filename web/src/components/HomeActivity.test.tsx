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
  workflows: {
    launched: 6,
    done: 3,
    failed: 1,
    cancelled: 1,
    in_progress: 1,
    active_ms: 3_725_000,
    waiting: {
      gate_ms: 600_000,
      user_ms: 1_800_000,
      queue_ms: 0,
      stopped_ms: 0,
      other_ms: 0,
      not_recorded_ms: 0,
    },
  },
  rework: {
    cost: { kind: 'estimated', usd: 1.5, unknown_calls: 0 },
    step_cost: { kind: 'estimated', usd: 6, unknown_calls: 1 },
    share: 0.25,
  },
}

const EMPTY_WORKFLOWS: Activity['workflows'] = {
  launched: 0,
  done: 0,
  failed: 0,
  cancelled: 0,
  in_progress: 0,
  active_ms: 0,
  waiting: {
    gate_ms: 0,
    user_ms: 0,
    queue_ms: 0,
    stopped_ms: 0,
    other_ms: 0,
    not_recorded_ms: 0,
  },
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
        workflows: EMPTY_WORKFLOWS,
        rework: {
          cost: { kind: 'recorded', usd: 0, unknown_calls: 0 },
          step_cost: { kind: 'recorded', usd: 0, unknown_calls: 0 },
          share: null,
        },
      },
    })

    expect(card(markup, 'Sessions')).toContain('0')
    expect(card(markup, 'Sessions')).not.toContain('Claude Code')
  })

  it('shows the Workflows card: how many were launched, their status, Active and Waiting time', () => {
    const text = card(render(), 'Workflows')

    expect(text).toContain('6')
    expect(text).toContain('Workflows launched in the period')
    expect(text).toContain('Done 3')
    expect(text).toContain('Failed 1')
    expect(text).toContain('Cancelled 1')
    expect(text).toContain('In progress 1')
    expect(text).toContain('Active time 1h02m')
    expect(text).toContain('Waiting time 40m00s')
  })

  it('shows the Rework cost card: its cost and its share of the launched Workflows Step cost', () => {
    const text = card(render(), 'Rework cost')

    expect(text).toContain('~$1.5000')
    expect(text).toContain('Workflows launched in the period')
    expect(text).toContain('25.0% of their Step cost')
    expect(text).toContain('~$6.0000 +?')
  })

  it('says a Rework cost that was not recorded, and shows no share without one', () => {
    const base = ACTIVITY.rework
    const unrecorded = card(
      render({ activity: { ...ACTIVITY, rework: { ...base, cost: null, share: null } } }),
      'Rework cost',
    )
    const free = card(
      render({ activity: { ...ACTIVITY, rework: { ...base, share: null } } }),
      'Rework cost',
    )

    expect(unrecorded).toContain('not recorded')
    expect(unrecorded).not.toContain('%')
    expect(free).not.toContain('%')
  })

  it('shows zeros for a Period that launched no Workflow', () => {
    const text = card(
      render({ activity: { ...ACTIVITY, workflows: EMPTY_WORKFLOWS } }),
      'Workflows',
    )

    expect(text).toContain('0')
    expect(text).toContain('Active time 0s')
    expect(text).toContain('Waiting time 0s')
  })
})
