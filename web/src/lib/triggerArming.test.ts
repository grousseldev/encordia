import { describe, expect, it } from 'vitest'
import { startPoint, triggerDetail } from '../test-data'
import { armDisabled, armingBody, armingPlace, armRefusal, armTarget } from './triggerArming'
import { NEW_WORKFLOW_WORKTREE, type WorkflowWorktreeChoice } from './workflowWorktree'

const available: WorkflowWorktreeChoice = {
  available: true,
  startPoints: [startPoint()],
  from: 'origin/main',
}
const unavailable: WorkflowWorktreeChoice = { available: false, reason: 'the root is dirty' }

describe('armingPlace', () => {
  it('is a new Workflow worktree from the chosen Start point when that is the choice', () => {
    expect(armingPlace(NEW_WORKFLOW_WORKTREE, '/work/app', available)).toEqual({
      newWorktree: { from: 'origin/main' },
    })
  })

  it('is the directory chosen when it is the root or a worktree', () => {
    expect(armingPlace('/work/app-wt', '/work/app', available)).toEqual({ cwd: '/work/app-wt' })
  })

  it('falls back to the project root when the new Workflow worktree became unavailable', () => {
    expect(armingPlace(NEW_WORKFLOW_WORKTREE, '/work/app', unavailable)).toEqual({
      cwd: '/work/app',
    })
  })
})

describe('armingBody', () => {
  it('names no place for a template with a Start ref', () => {
    expect(armingBody('0a1b', { startRef: true })).toEqual({ fingerprint: '0a1b' })
    expect(armingPlace('/work/app', '/work/app', available, 'origin/{{source}}')).toEqual({
      startRef: true,
    })
  })

  it('sends the fingerprint read and `new_worktree.from`, with no `cwd`', () => {
    expect(armingBody('0a1b2c3d4e5f6071', { newWorktree: { from: 'origin/main' } })).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      new_worktree: { from: 'origin/main' },
    })
  })

  it('sends the fingerprint read and `cwd`, with no `new_worktree`', () => {
    expect(armingBody('0a1b2c3d4e5f6071', { cwd: '/work/app' })).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      cwd: '/work/app',
    })
  })
})

describe('armingBody with a Baseline check', () => {
  it('sends `include_current` as the user chose when the dialog asked', () => {
    expect(armingBody('0a1b2c3d4e5f6071', { cwd: '/work/app' }, true)).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      cwd: '/work/app',
      include_current: true,
    })
    expect(armingBody('0a1b2c3d4e5f6071', { cwd: '/work/app' }, false)).toEqual({
      fingerprint: '0a1b2c3d4e5f6071',
      cwd: '/work/app',
      include_current: false,
    })
  })
})

describe('armDisabled', () => {
  it('is false for a valid trigger with nothing on its way', () => {
    expect(armDisabled(triggerDetail(), false)).toBe(false)
  })

  it('is true while an arm request is on its way', () => {
    expect(armDisabled(triggerDetail(), true)).toBe(true)
  })

  it('is true when the file has errors', () => {
    const detail = triggerDetail({
      state: 'invalid',
      errors: [{ line: 3, message: 'unknown template `nope`' }],
    })

    expect(armDisabled(detail, false)).toBe(true)
  })

  it.each(['invalid', 'removed'] as const)('is true for a %s trigger even with no error listed', (state) => {
    expect(armDisabled(triggerDetail({ state }), false)).toBe(true)
  })
})

describe('armRefusal', () => {
  it('tells a 409 as files that changed since they were read, with the server text', () => {
    const message = armRefusal(409, 'the files changed since you read them')

    expect(message).toContain('changed')
    expect(message).toContain('the files changed since you read them')
  })

  it('shows the server text as it is for any other refusal', () => {
    expect(armRefusal(422, 'trigger "nightly" is invalid')).toBe('trigger "nightly" is invalid')
  })
})

describe('armTarget', () => {
  it('is loading until the detail is read, unless the read failed', () => {
    expect(armTarget(undefined, false)).toEqual({ state: 'loading' })
    expect(armTarget(undefined, true)).toMatchObject({ state: 'unavailable' })
  })

  it('is unavailable for a trigger the project no longer has', () => {
    expect(armTarget(null, false)).toEqual({
      state: 'unavailable',
      message: 'This trigger is no longer in the project.',
    })
  })

  it('is ready with the detail read', () => {
    const detail = triggerDetail()

    expect(armTarget(detail, false)).toEqual({ state: 'ready', detail })
  })

  it('keeps the last detail over a failed refetch', () => {
    const detail = triggerDetail()

    expect(armTarget(detail, true)).toEqual({ state: 'ready', detail })
  })
})
