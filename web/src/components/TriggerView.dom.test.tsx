// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TriggerDetail } from '../bindings/TriggerDetail'
import { checkTrigger } from '../lib/api'
import { TRIGGER_NOW, firing, localInstant, pendingOccurrence, triggerDetail } from '../test-data'
import { TriggerView } from './TriggerView'

vi.mock('../lib/api', () => ({ checkTrigger: vi.fn() }))

afterEach(cleanup)

function open(overrides: Partial<TriggerDetail> = {}) {
  render(
    <MemoryRouter>
      <TriggerView detail={triggerDetail(overrides)} projectId={12} projectLabel="my-app" />
    </MemoryRouter>,
  )
}

function section(name: string): HTMLElement {
  return screen.getByRole('region', { name })
}

describe('the trigger page, header', () => {
  it('names the trigger with its kind, template, state and description, and links back to the project', () => {
    open({ state: 'armed', kind: 'workflow_end', template: 'impl', description: 'Implement each spec' })

    expect(screen.getByRole('heading', { name: 'nightly' })).toBeTruthy()
    expect(screen.getByText('armed')).toBeTruthy()
    expect(screen.getByText('workflow end')).toBeTruthy()
    expect(screen.getByRole('link', { name: 'impl' }).getAttribute('href')).toBe(
      '/projects/12/templates/impl',
    )
    expect(screen.getByText('Implement each spec')).toBeTruthy()
    expect(screen.getByRole('link', { name: '← my-app' }).getAttribute('href')).toBe('/projects/12')
  })

  it('says where its Workflows run once it is armed', () => {
    open({ state: 'armed', place: { new_worktree: { from: 'origin/main' } } })

    expect(screen.getByText('Workflow worktree from origin/main', { exact: false })).toBeTruthy()
  })
})

describe('the trigger page, Last check and Next due time', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(new Date(TRIGGER_NOW))
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  const time = (day: number, hour: number, minute: number) =>
    new Date(2026, 0, day, hour, minute).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  const lastCheck = (overrides: Partial<NonNullable<TriggerDetail['last_check']>> = {}) => ({
    started_at: localInstant(2, 9, 0),
    ended_at: localInstant(2, 9, 0),
    outcome: 'found' as const,
    found: 3,
    baseline: false,
    manual: false,
    workflow_id: null,
    ...overrides,
  })

  it('shows the Last check under Armed, with its occurrences and Baseline mark', () => {
    open({ state: 'armed', armed_at: localInstant(1, 8, 0), last_check: lastCheck({ baseline: true }) })

    expect(screen.getByText(`Last check ${time(2, 9, 0)} · 3 occurrences · baseline`)).toBeTruthy()
  })

  it('words each result: one occurrence, nothing found, failed', () => {
    open({ state: 'armed', last_check: lastCheck({ found: 1 }) })
    expect(screen.getByText(`Last check ${time(2, 9, 0)} · 1 occurrence`)).toBeTruthy()
    cleanup()

    open({ state: 'armed', last_check: lastCheck({ found: 0 }) })
    expect(screen.getByText(`Last check ${time(2, 9, 0)} · nothing found`)).toBeTruthy()
    cleanup()

    open({ state: 'armed', last_check: lastCheck({ outcome: 'failed', found: null, baseline: true }) })
    expect(screen.getByText(`Last check ${time(2, 9, 0)} · failed · baseline`)).toBeTruthy()
  })

  it('says since when a check is running, and when the trigger is next due', () => {
    open({ state: 'armed', checking_since: localInstant(2, 11, 55), next_due: 'after_current_check' })

    expect(screen.getByText(`checking since ${time(2, 11, 55)}`)).toBeTruthy()
    expect(screen.getByText('Next after the current check')).toBeTruthy()
    cleanup()

    open({ state: 'armed', next_due: 'at_once' })
    expect(screen.getByText('Next at once')).toBeTruthy()
    cleanup()

    open({ state: 'armed', next_due: { at: localInstant(2, 15, 32) } })
    expect(screen.getByText(`Next ${time(2, 15, 32)}`)).toBeTruthy()
  })

  it('says Manual only where the next due time would be', () => {
    open({ state: 'armed', kind: 'command', manual_only: true })

    expect(screen.getByText('Manual only')).toBeTruthy()
    expect(screen.queryByText('Next', { exact: false })).toBeNull()
  })

  it('shows no line when there is none', () => {
    open({ state: 'armed' })

    expect(screen.queryByText('Last check', { exact: false })).toBeNull()
    expect(screen.queryByText('checking since', { exact: false })).toBeNull()
    expect(screen.queryByText('Next', { exact: false })).toBeNull()
  })

  it('adds the date when the time is not today, and keeps the relative time in the title', () => {
    open({
      state: 'armed',
      last_check: lastCheck({ ended_at: localInstant(2, 11, 48) }),
      next_due: { at: localInstant(3, 3, 0) },
    })

    const next = screen.getByText('Next', { exact: false })
    expect(next.textContent).toContain(
      new Date(2026, 0, 3).toLocaleDateString([], { month: 'short', day: 'numeric' }),
    )
    expect(next.getAttribute('title')).toBe('in 15 h')
    expect(screen.getByText('Last check', { exact: false }).getAttribute('title')).toBe('12 min ago')
  })
})

describe('the trigger page, Firings', () => {
  it('says there is none yet', () => {
    open()

    expect(within(section('Firings')).getByText('No Firing yet.')).toBeTruthy()
  })

  it('lists each Firing with its date, key, Subject, outcome, reason and a link to its Workflow', () => {
    open({
      firings: [
        firing({ id: 2, key: 'k2', outcome: 'refused', reason: 'branch gone', workflow_id: null }),
        firing({ id: 1, key: 'k1', subject: 'pr-3', workflow_id: 7 }),
      ],
    })

    const rows = within(section('Firings')).getAllByRole('row').slice(1)
    expect(rows).toHaveLength(2)
    expect(within(rows[0]).getByText('k2')).toBeTruthy()
    expect(within(rows[0]).getByText('refused')).toBeTruthy()
    expect(within(rows[0]).getByText('branch gone')).toBeTruthy()
    expect(within(rows[0]).queryByRole('link')).toBeNull()
    expect(within(rows[1]).getByText('k1')).toBeTruthy()
    expect(within(rows[1]).getByText('pr-3')).toBeTruthy()
    expect(within(rows[1]).getByText('launched')).toBeTruthy()
    expect(within(rows[1]).getByRole('link', { name: 'Workflow 7' }).getAttribute('href')).toBe(
      '/workflows/7',
    )
  })

  it('links the Subject of a Workflow-end Firing to the ended Workflow', () => {
    open({
      firings: [firing({ key: '5', subject: '5', values: { 'workflow-id': '5' } })],
    })

    expect(within(section('Firings')).getByRole('link', { name: '5' }).getAttribute('href')).toBe(
      '/workflows/5',
    )
  })

  it('says a due time lapsed and a refused one is lost', () => {
    open({
      firings: [
        firing({ id: 2, outcome: 'refused', workflow_id: null, lapsed: true, reason: 'gone' }),
        firing({ id: 1, outcome: 'deferred', workflow_id: null, lapsed: true }),
      ],
    })

    const rows = within(section('Firings')).getAllByRole('row').slice(1)
    expect(rows[0].textContent).toContain('lost')
    expect(rows[1].textContent).toContain('lapsed')
  })

  it('says a Firing was made by a Manual check', () => {
    open({ firings: [firing({ id: 2, manual: true }), firing({ id: 1 })] })

    const rows = within(section('Firings')).getAllByRole('row').slice(1)
    expect(rows[0].textContent).toContain('by hand')
    expect(rows[1].textContent).not.toContain('by hand')
  })
})

describe('the trigger page, pending Occurrences', () => {
  it('says there is none', () => {
    open()

    expect(within(section('Pending Occurrences')).getByText('No pending Occurrence.')).toBeTruthy()
  })

  it('lists each with its key and Subject', () => {
    open({ pending: [pendingOccurrence({ key: 'late', subject: 'pr-3' })] })

    const pending = within(section('Pending Occurrences'))
    expect(pending.getByText('late')).toBeTruthy()
    expect(pending.getByText('pr-3')).toBeTruthy()
  })
})

describe('the trigger page, check failures', () => {
  it('says there is none', () => {
    open()

    expect(within(section('Check failures')).getByText('No check failure.')).toBeTruthy()
  })

  it('lists each failure with its reason, newest first', () => {
    open({
      failures: [
        { at: '2026-01-03T00:00:00Z', reason: 'timeout' },
        { at: '2026-01-02T00:00:00Z', reason: 'unreadable output' },
      ],
    })

    const items = within(section('Check failures')).getAllByRole('listitem')
    expect(items[0].textContent).toContain('timeout')
    expect(items[1].textContent).toContain('unreadable output')
  })
})

describe('the trigger page, missed ends', () => {
  it('says there is none', () => {
    open()

    expect(within(section('Missed Workflow ends')).getByText('No missed Workflow end.')).toBeTruthy()
  })

  it('says why each Workflow end was missed, linking to the Workflow', () => {
    open({
      missed: [
        { workflow_id: 8, cause: 'paused', at: '2026-01-03T00:00:00Z' },
        { workflow_id: 4, cause: 'needs_review', at: '2026-01-02T00:00:00Z' },
      ],
    })

    const items = within(section('Missed Workflow ends')).getAllByRole('listitem')
    expect(items[0].textContent).toContain('missed: Workflow 8 ended while paused')
    expect(items[1].textContent).toContain('missed: Workflow 4 ended while needing review')
    expect(within(items[0]).getByRole('link', { name: 'Workflow 8' }).getAttribute('href')).toBe(
      '/workflows/8',
    )
  })
})

describe('the trigger page, agent checks', () => {
  it('totals the cost of its checks and lists their sessions, linked to the session page', () => {
    open({
      kind: 'agent',
      check_cost: { kind: 'estimated', usd: 0.0123, unknown_calls: 2 },
      check_sessions: [
        {
          source: 'claude-code',
          session_id: 's-2',
          at: '2026-01-02T04:00:00Z',
          cost: { kind: 'estimated', usd: 0.01, unknown_calls: 0 },
        },
        {
          source: 'opencode',
          session_id: 's-1',
          at: '2026-01-02T03:30:00Z',
          cost: { kind: 'unknown', usd: null, unknown_calls: 2 },
        },
      ],
    })

    const checks = section('Agent checks')
    expect(within(checks).getByText('~$0.0123 +?')).toBeTruthy()
    const rows = within(checks).getAllByRole('row').slice(1)
    expect(rows).toHaveLength(2)
    expect(within(rows[0]).getByText('~$0.0100')).toBeTruthy()
    expect(within(rows[0]).getByRole('link').getAttribute('href')).toBe('/sessions/claude-code/s-2')
    expect(within(rows[1]).getByText('$?')).toBeTruthy()
    expect(within(rows[1]).getByRole('link').getAttribute('href')).toBe('/sessions/opencode/s-1')
  })

  it('shows a Recorded cost as recorded', () => {
    open({ kind: 'agent', check_cost: { kind: 'recorded', usd: 0.5, unknown_calls: 0 } })

    expect(within(section('Agent checks')).getByText('$0.5000')).toBeTruthy()
  })

  it('says no check ran yet', () => {
    open({ kind: 'agent', check_cost: { kind: 'unknown', usd: null, unknown_calls: 0 } })

    expect(within(section('Agent checks')).getByText('No check session yet.')).toBeTruthy()
  })

  it('has no such section for a trigger that is no agent', () => {
    open({ kind: 'cron', check_cost: null, check_sessions: [] })

    expect(screen.queryByRole('region', { name: 'Agent checks' })).toBeNull()
  })
})

describe('the trigger page, Check now', () => {
  it('is in the header and asks for a Manual check of the trigger', async () => {
    vi.mocked(checkTrigger).mockResolvedValue({ ok: true })
    open({ state: 'armed', manual_check: { available: true, reason: null } })

    fireEvent.click(screen.getByRole('button', { name: 'Check now' }))

    await waitFor(() =>
      expect(checkTrigger).toHaveBeenCalledExactlyOnceWith({ projectId: 12, name: 'nightly' }),
    )
  })

  it('is greyed with the reason while a check of the trigger runs', () => {
    open({ state: 'armed', manual_check: { available: false, reason: 'checking' } })

    const button = screen.getByRole('button', { name: 'Check now: checking' }) as HTMLButtonElement

    expect(button.disabled).toBe(true)
  })

  it('is not there on a workflow_end trigger', () => {
    open({ kind: 'workflow_end', state: 'armed', manual_check: null })

    expect(screen.queryByRole('button', { name: /Check now/ })).toBeNull()
  })
})

describe('the trigger page, a trigger that only has history', () => {
  it('shows it as removed with its history, and offers no way to check it', () => {
    open({
      state: 'removed',
      description: null,
      kind: null,
      template: null,
      texts: [],
      manual_check: { available: false, reason: 'removed' },
      firings: [firing({ key: 'k-1', workflow_id: 7 })],
      failures: [{ at: '2026-01-01T10:00:00Z', reason: 'gh: not logged in' }],
    })

    expect(screen.getByText('removed')).toBeTruthy()
    expect(within(section('Firings')).getByText('k-1')).toBeTruthy()
    expect(within(section('Check failures')).getByText(/gh: not logged in/)).toBeTruthy()
    const check = screen.getByRole('button', { name: /Check now/ }) as HTMLButtonElement
    expect(check.disabled).toBe(true)
    expect(screen.queryByRole('button', { name: /Arm/ })).toBeNull()
  })

  it('shows the agent checks it still has', () => {
    open({
      state: 'removed',
      kind: null,
      texts: [],
      manual_check: { available: false, reason: 'removed' },
      check_cost: { kind: 'estimated', usd: 0.01, unknown_calls: 0 },
      check_sessions: [
        {
          source: 'omp',
          session_id: 's-1',
          at: '2026-01-02T03:30:00Z',
          cost: { kind: 'estimated', usd: 0.01, unknown_calls: 0 },
        },
      ],
    })

    const rows = within(section('Agent checks')).getAllByRole('row').slice(1)
    expect(rows).toHaveLength(1)
    expect(within(rows[0]).getByRole('link').getAttribute('href')).toBe('/sessions/omp/s-1')
  })
})
