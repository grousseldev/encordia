import { afterEach, describe, expect, it, vi } from 'vitest'
import { activityPeriod, periodBounds } from './activityPeriod'

afterEach(() => {
  vi.unstubAllEnvs()
})

describe('activityPeriod', () => {
  it('is 7 days by default and for any unknown value, and 30 days for ?period=30d', () => {
    expect(activityPeriod(null)).toBe('7d')
    expect(activityPeriod('7d')).toBe('7d')
    expect(activityPeriod('30d')).toBe('30d')
    expect(activityPeriod('90d')).toBe('7d')
    expect(activityPeriod('')).toBe('7d')
  })
})

describe('periodBounds', () => {
  it('runs from local midnight of day J − (N − 1) to local midnight tomorrow', () => {
    vi.stubEnv('TZ', 'Asia/Kolkata')
    const now = new Date('2026-11-02T10:30:00Z')

    // Kolkata is UTC+05:30 all year: it is 16:00 on 2 November there.
    expect(periodBounds('7d', now)).toEqual({
      from: '2026-10-26T18:30:00.000Z',
      to: '2026-11-02T18:30:00.000Z',
    })
    expect(periodBounds('30d', now)).toEqual({
      from: '2026-10-03T18:30:00.000Z',
      to: '2026-11-02T18:30:00.000Z',
    })
  })

  it('follows the time zone: the calendar day is the browser’s, not UTC’s', () => {
    vi.stubEnv('TZ', 'America/Los_Angeles')
    // 03:00 UTC on 2 November is still the evening of the 1st in Los Angeles.
    const now = new Date('2026-11-02T03:00:00Z')

    // The clocks went back early on 1 November (PDT −07:00 to PST −08:00):
    // the first midnight is PDT, the last one PST.
    expect(periodBounds('7d', now)).toEqual({
      from: '2026-10-26T07:00:00.000Z',
      to: '2026-11-02T08:00:00.000Z',
    })
  })

  it('counts calendar days across a change of clocks, each bound at its own local midnight', () => {
    vi.stubEnv('TZ', 'Europe/Paris')
    // The clocks went back on 25 October 2026 (CEST +02:00 to CET +01:00).
    const now = new Date('2026-10-27T12:00:00Z')

    expect(periodBounds('7d', now)).toEqual({
      from: '2026-10-20T22:00:00.000Z',
      to: '2026-10-27T23:00:00.000Z',
    })
  })
})
