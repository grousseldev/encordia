import { describe, expect, it } from 'vitest'
import type { TriggerState } from '../bindings/TriggerState'
import { byHandMark, triggerActions, triggerBadge } from './triggerState'

describe('triggerBadge', () => {
  it.each<[TriggerState, string]>([
    ['unarmed', 'not armed'],
    ['armed', 'armed'],
    ['needs_review', 'needs review'],
    ['invalid', 'invalid'],
    ['removed', 'removed'],
  ])('words %s as "%s"', (state, label) => {
    expect(triggerBadge(state).label).toBe(label)
  })

  it('gives each state its own colours, so no two badges look alike', () => {
    const states: TriggerState[] = ['unarmed', 'armed', 'needs_review', 'invalid', 'removed']

    const styles = new Set(states.map((state) => triggerBadge(state).style))

    expect(styles.size).toBe(states.length)
  })
})

describe('triggerActions', () => {
  it.each<[TriggerState, string[]]>([
    ['unarmed', ['arm']],
    ['armed', ['rearm', 'disarm']],
    ['needs_review', ['rearm', 'disarm']],
    ['invalid', []],
    ['removed', []],
  ])('offers %s the actions %j', (state, actions) => {
    expect(triggerActions(state)).toEqual(actions)
  })
})

describe('byHandMark', () => {
  it('marks a check or a Firing made by a Manual check', () => {
    expect(byHandMark(true)).toBe(' · by hand')
  })

  it('says nothing for a scheduled one', () => {
    expect(byHandMark(false)).toBe('')
  })
})
