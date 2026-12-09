import { describe, expect, it } from 'vitest'
import { statusTone, type Status } from './statusTone'

const STATUSES: Status[] = ['pending', 'running', 'waiting', 'done', 'failed', 'stopped', 'cancelled']

describe('statusTone', () => {
  it('gives every status a tone and a fill', () => {
    for (const status of STATUSES) {
      const { tone, fill } = statusTone(status)
      expect(['info', 'success', 'warning', 'error', 'muted', 'pale']).toContain(tone)
      expect(['tint', 'outline', 'solid']).toContain(fill)
    }
  })

  it('draws stopped pale with an outline', () => {
    expect(statusTone('stopped')).toEqual({ tone: 'pale', fill: 'outline' })
  })

  it('makes only failed an error', () => {
    expect(STATUSES.filter((status) => statusTone(status).tone === 'error')).toEqual(['failed'])
  })

  it('follows the table of the spec', () => {
    expect(statusTone('running')).toEqual({ tone: 'info', fill: 'tint' })
    expect(statusTone('done')).toEqual({ tone: 'success', fill: 'tint' })
    expect(statusTone('waiting')).toEqual({ tone: 'warning', fill: 'tint' })
    expect(statusTone('pending')).toEqual({ tone: 'muted', fill: 'tint' })
    expect(statusTone('cancelled')).toEqual({ tone: 'muted', fill: 'solid' })
  })
})
