import { renderToStaticMarkup } from 'react-dom/server'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TriggerRow } from '../bindings/TriggerRow'
import type { LastCheck } from '../bindings/LastCheck'
import { TRIGGER_NOW, localInstant, triggerPause, triggerRow } from '../test-data'
import { ProjectTriggers } from './ProjectTriggers'

function render(triggers: TriggerRow[] | null, error: string | null = null) {
  return renderToStaticMarkup(
    <MemoryRouter>
    <ProjectTriggers
      projectId={12}
      triggers={triggers}
      error={error}
      actionError={null}
      busy={false}
      pause={{ state: triggerPause(), error: null, busy: false, onSet: () => {} }}
      onArm={() => {}}
      onDisarm={() => {}}
    />
    </MemoryRouter>,
  )
}

describe('ProjectTriggers', () => {
  it('lists each trigger with its name, kind, target template and state badge', () => {
    const markup = render([
      triggerRow({ name: 'nightly', kind: 'cron', template: 'deps', state: 'armed' }),
      triggerRow({ name: 'chain', kind: 'workflow_end', template: 'feature-impl', state: 'unarmed' }),
    ])

    expect(markup).toContain('>nightly<')
    expect(markup).toContain('>cron<')
    expect(markup).toContain('>deps<')
    expect(markup).toContain('>armed<')
    expect(markup).toContain('>chain<')
    expect(markup).toContain('>workflow end<')
    expect(markup).toContain('>feature-impl<')
    expect(markup).toContain('>not armed<')
  })

  it('offers Arm on an unarmed trigger, Re-arm and Disarm on an armed one', () => {
    const unarmed = render([triggerRow({ state: 'unarmed' })])
    const armed = render([triggerRow({ state: 'armed' })])

    expect(unarmed).toContain('>Arm<')
    expect(unarmed).not.toContain('>Disarm<')
    expect(armed).toContain('>Re-arm<')
    expect(armed).toContain('>Disarm<')
    expect(armed).not.toContain('>Arm<')
  })

  it('offers Re-arm on a trigger that needs review', () => {
    expect(render([triggerRow({ state: 'needs_review' })])).toContain('>Re-arm<')
  })

  it('lists the errors of an invalid trigger and offers no way to arm it', () => {
    const markup = render([
      triggerRow({
        state: 'invalid',
        errors: [{ line: 4, message: 'unknown template `nope`' }],
      }),
    ])

    expect(markup).toContain('>invalid<')
    expect(markup).toContain('line 4')
    expect(markup).toContain('unknown template `nope`')
    expect(markup).not.toContain('>Arm<')
    expect(markup).not.toContain('>Re-arm<')
  })

  it('offers nothing on a removed trigger', () => {
    const markup = render([triggerRow({ state: 'removed' })])

    expect(markup).toContain('>removed<')
    expect(markup).not.toContain('<button')
  })

  it('shows the latest check failure while the last check failed', () => {
    const markup = render([
      triggerRow({
        state: 'armed',
        latest_failure: { at: '2026-01-01T10:00:00Z', reason: 'gh: not logged in' },
        last_check: check({ outcome: 'failed', found: null }),
      }),
    ])

    expect(markup).toContain('gh: not logged in')
    expect(markup).toContain(new Date('2026-01-01T10:00:00Z').toLocaleString())
  })

  it('hides the latest check failure once a later check succeeded', () => {
    const failure = { at: '2026-01-01T10:00:00Z', reason: 'gh: not logged in' }
    const found = render([
      triggerRow({ state: 'armed', latest_failure: failure, last_check: check({ found: 3 }) }),
    ])
    const nothing = render([
      triggerRow({ state: 'armed', latest_failure: failure, last_check: check({ found: 0 }) }),
    ])
    const baseline = render([
      triggerRow({
        state: 'armed',
        latest_failure: failure,
        last_check: check({ found: 0, baseline: true }),
      }),
    ])

    for (const markup of [found, nothing, baseline]) {
      expect(markup).not.toContain('gh: not logged in')
      expect(markup).not.toContain('Check failed')
    }
  })

  it('hides the latest check failure when there is no last check', () => {
    const markup = render([
      triggerRow({
        state: 'armed',
        latest_failure: { at: '2026-01-01T10:00:00Z', reason: 'gh: not logged in' },
        last_check: null,
      }),
    ])

    expect(markup).not.toContain('gh: not logged in')
    expect(markup).not.toContain('Check failed')
  })

  it('says it is loading, and says where trigger files go when there are none', () => {
    expect(render(null)).toContain('Loading triggers')
    expect(render([])).toContain('.vibetrace/triggers/')
  })

  it('shows why the list could not be read', () => {
    expect(render(null, 'Could not read the triggers: 500')).toContain(
      'Could not read the triggers: 500',
    )
  })

  it('disables the buttons while a request is on its way', () => {
    const markup = renderToStaticMarkup(
      <MemoryRouter>
        <ProjectTriggers
          projectId={12}
          triggers={[triggerRow({ state: 'armed' })]}
          error={null}
          actionError={null}
          busy={true}
          pause={{ state: triggerPause(), error: null, busy: false, onSet: () => {} }}
          onArm={() => {}}
          onDisarm={() => {}}
        />
      </MemoryRouter>,
    )

    expect(markup.match(/<button[^>]*disabled=""/g)).toHaveLength(2)
  })
})

function check(overrides: Partial<LastCheck> = {}): LastCheck {
  return {
    started_at: localInstant(2, 9, 0),
    ended_at: localInstant(2, 9, 0),
    outcome: 'found',
    found: 3,
    baseline: false,
    manual: false,
    workflow_id: null,
    ...overrides,
  }
}

function time(day: number, hour: number, minute: number): string {
  return new Date(2026, 0, day, hour, minute).toLocaleTimeString([], {
    hour: 'numeric',
    minute: '2-digit',
  })
}

describe('ProjectTriggers, Last check and Next due time', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(new Date(TRIGGER_NOW))
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  function line(overrides: Partial<TriggerRow>): string {
    return render([triggerRow({ state: 'armed', ...overrides })])
  }

  it('says how many occurrences the last check found', () => {
    expect(line({ last_check: check({ found: 3 }) })).toContain(
      `Last check ${time(2, 9, 0)} · 3 occurrences`,
    )
    expect(line({ last_check: check({ found: 1 }) })).toContain(
      `Last check ${time(2, 9, 0)} · 1 occurrence<`,
    )
  })

  it('says nothing found when the last check found none', () => {
    expect(line({ last_check: check({ found: 0 }) })).toContain(
      `Last check ${time(2, 9, 0)} · nothing found`,
    )
  })

  it('says a check failed, and marks a Baseline check', () => {
    const failed = line({ last_check: check({ outcome: 'failed', found: null }) })
    const baseline = line({ last_check: check({ baseline: true }) })
    const both = line({ last_check: check({ outcome: 'failed', found: null, baseline: true }) })

    expect(failed).toContain(`Last check ${time(2, 9, 0)} · failed<`)
    expect(baseline).toContain(`Last check ${time(2, 9, 0)} · 3 occurrences · baseline`)
    expect(both).toContain(`Last check ${time(2, 9, 0)} · failed · baseline`)
  })

  it('says a Last check was made by hand', () => {
    const manual = line({ last_check: check({ manual: true }) })
    const both = line({ last_check: check({ baseline: true, manual: true }) })

    expect(manual).toContain(`Last check ${time(2, 9, 0)} · 3 occurrences · by hand`)
    expect(both).toContain(`Last check ${time(2, 9, 0)} · 3 occurrences · baseline · by hand`)
    expect(line({ last_check: check() })).not.toContain('by hand')
  })

  it('says since when a check is running', () => {
    expect(line({ checking_since: localInstant(2, 11, 55) })).toContain(
      `checking since ${time(2, 11, 55)}`,
    )
  })

  it('says when the trigger is next due, at once, or after the current check', () => {
    expect(line({ next_due: { at: localInstant(2, 15, 32) } })).toContain(
      `Next ${time(2, 15, 32)}`,
    )
    expect(line({ next_due: 'at_once' })).toContain('Next at once')
    expect(line({ next_due: 'after_current_check' })).toContain('Next after the current check')
  })

  it('says Manual only where the next due time would be', () => {
    const markup = line({ manual_only: true, state: 'armed' })

    expect(markup).toContain('Manual only')
    expect(markup).not.toContain('Next')
  })

  it('shows no line when there is no last check, no running check and no next due time', () => {
    const markup = line({})

    expect(markup).not.toContain('Last check')
    expect(markup).not.toContain('checking since')
    expect(markup).not.toContain('Next')
  })

  it('adds the date when the time is not today', () => {
    const date = new Date(2026, 0, 3).toLocaleDateString([], { month: 'short', day: 'numeric' })
    const markup = line({
      last_check: check({ ended_at: localInstant(1, 23, 0) }),
      next_due: { at: localInstant(3, 3, 0) },
    })

    expect(markup).toContain(new Date(2026, 0, 1).toLocaleDateString([], { month: 'short', day: 'numeric' }))
    expect(markup).toContain(date)
    expect(line({ last_check: check() })).not.toContain(
      new Date(2026, 0, 2).toLocaleDateString([], { month: 'short', day: 'numeric' }),
    )
  })

  it('keeps the relative time in the title', () => {
    const markup = line({
      last_check: check({ ended_at: localInstant(2, 11, 48) }),
      next_due: { at: localInstant(2, 12, 4) },
    })

    expect(markup).toContain('title="12 min ago"')
    expect(markup).toContain('title="in 4 min"')
    expect(markup).not.toContain('>12 min ago<')
  })
})
