import { describe, expect, it } from 'vitest'
import { subscriptionRow } from '../test-data'
import { cancelTracking, confirmTracking, requestTracking } from './subscriptionTracking'

const claudeCode = subscriptionRow({ source: 'claude-code', channel: 'cache', tracked: false })
const opencode = subscriptionRow({ source: 'opencode', channel: 'token', tracked: false })

describe('tracking a Source', () => {
  it('turns the cache channel on at once, with no confirmation', () => {
    expect(requestTracking(claudeCode, true)).toEqual({
      confirming: null,
      send: { source: 'claude-code', tracked: true },
    })
  })

  it('asks for a confirmation before turning the token channel on, and sends nothing yet', () => {
    expect(requestTracking(opencode, true)).toEqual({ confirming: 'opencode', send: null })
  })

  it('sends the token channel once the user confirmed', () => {
    expect(confirmTracking('opencode')).toEqual({
      confirming: null,
      send: { source: 'opencode', tracked: true },
    })
  })

  it('sends nothing when the user cancels the confirmation', () => {
    expect(cancelTracking()).toEqual({ confirming: null, send: null })
  })

  it.each([claudeCode, opencode])('turns $source off at once, with no confirmation', (row) => {
    expect(requestTracking({ ...row, tracked: true }, false)).toEqual({
      confirming: null,
      send: { source: row.source, tracked: false },
    })
  })
})
