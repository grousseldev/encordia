import { describe, expect, it } from 'vitest'
import type { TriggerState } from '../bindings/TriggerState'
import type { ManualCheckBlock } from '../bindings/ManualCheckBlock'
import { byHandMark, manualCheckButton, triggerActions, triggerBadge } from './triggerState'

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

  it('says nothing for a due one', () => {
    expect(byHandMark(false)).toBe('')
  })
})

describe('manualCheckButton', () => {
  const available = { available: true, reason: null }

  it('offers no button on a trigger with nothing to check by hand (workflow_end)', () => {
    expect(manualCheckButton('workflow_end', null)).toBeNull()
  })

  it('is available on an armed trigger, and says an agent trigger starts a paid session', () => {
    const cron = manualCheckButton('cron', available)
    const command = manualCheckButton('command', available)
    const agent = manualCheckButton('agent', available)

    expect(cron).toEqual({ label: 'Check now', available: true, reason: null, title: 'Check now' })
    expect(command?.available).toBe(true)
    expect(agent?.available).toBe(true)
    expect(agent?.title).toBe('Check now: starts a paid agent session')
  })

  it.each<[ManualCheckBlock, string]>([
    ['not_armed', 'not armed'],
    ['needs_review', 'needs review'],
    ['invalid', 'invalid'],
    ['removed', 'removed'],
    ['paused', 'Trigger pause'],
    ['checking', 'checking'],
  ])('is greyed with the reason "%s" worded "%s"', (reason, text) => {
    const button = manualCheckButton('command', { available: false, reason })

    expect(button).toEqual({
      label: 'Check now',
      available: false,
      reason: text,
      title: `Check now: ${text}`,
    })
  })

  it('still says an agent trigger starts a paid session when greyed', () => {
    const button = manualCheckButton('agent', { available: false, reason: 'paused' })

    expect(button?.title).toBe('Check now: Trigger pause (starts a paid agent session)')
  })
})
