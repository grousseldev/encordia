import { describe, expect, it } from 'vitest'
import { freshnessLine } from './projectContext'

describe('freshnessLine', () => {
  const now = new Date('2026-12-09T12:00:00Z')

  it('gives the generated date and time, how long ago, and the Workflows done since', () => {
    const line = freshnessLine(
      { generated: '2026-12-09T10:00:00Z', workflows_done_since: 3 },
      now,
      'en-GB',
    )

    expect(line.text).toMatch(
      /^Generated \d{1,2} Dec 2026, \d{2}:\d{2} \(2 hours ago\) · 3 Workflows done since$/,
    )
    expect(line.title).toBe('2026-12-09T10:00:00Z')
  })

  it('leaves out the Workflows when their count is unknown', () => {
    const line = freshnessLine(
      { generated: '2026-12-09T11:59:30Z', workflows_done_since: null },
      now,
      'en-GB',
    )

    expect(line.text).toMatch(/^Generated \d{1,2} Dec 2026, \d{2}:\d{2} \(just now\)$/)
  })

  it('says the freshness is unknown without a generated time', () => {
    const line = freshnessLine({ generated: null, workflows_done_since: null }, now, 'en-GB')

    expect(line).toEqual({
      text: 'Freshness unknown: state.md has no generated time.',
      title: null,
    })
  })
})
