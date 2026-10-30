import { describe, expect, it } from 'vitest'
import { repositoryStatus, startPoint } from '../test-data'
import { workflowWorktreeChoice } from './workflowWorktree'

const root = repositoryStatus()
const defaultBranch = startPoint({ ref: 'origin/main' })
const featX = startPoint({ ref: 'feat-x', commit: 'f'.repeat(40) })
const dirty = startPoint({ ref: 'feat-y', clean: false, reason: '2 behind origin/feat-y' })

function choice(
  overrides: Partial<Parameters<typeof workflowWorktreeChoice>[0]> = {},
  chosen: string | null = null,
) {
  return workflowWorktreeChoice(
    {
      statuses: [root],
      repositoryError: null,
      startPoints: [defaultBranch, featX, dirty],
      startPointsError: null,
      ...overrides,
    },
    chosen,
  )
}

describe('workflowWorktreeChoice', () => {
  it('is available and starts from the Default branch, the first clean start point', () => {
    expect(choice()).toEqual({
      available: true,
      startPoints: [defaultBranch, featX, dirty],
      from: 'origin/main',
    })
  })

  it('starts from the first clean start point when the repository has no Default branch', () => {
    const result = choice({ startPoints: [dirty, featX] })

    expect(result).toMatchObject({ available: true, from: 'feat-x' })
  })

  it('keeps the start point the user chose while it is clean', () => {
    expect(choice({}, 'feat-x')).toMatchObject({ available: true, from: 'feat-x' })
  })

  it('falls back to the first clean start point when the chosen one is no longer clean', () => {
    expect(choice({}, 'feat-y')).toMatchObject({ available: true, from: 'origin/main' })
  })

  it('falls back to the first clean start point when the chosen one left the list', () => {
    expect(choice({}, 'gone')).toMatchObject({ available: true, from: 'origin/main' })
  })

  it('is unavailable, saying so, when no start point is clean', () => {
    expect(choice({ startPoints: [dirty] })).toEqual({
      available: false,
      reason: 'no start point is clean',
    })
    expect(choice({ startPoints: [] })).toEqual({
      available: false,
      reason: 'no start point is clean',
    })
  })

  it("gives the root's own reason when it is unavailable (no repository, git missing, bare)", () => {
    const unavailable = repositoryStatus({
      state: 'unavailable',
      reason: 'not a git working tree',
      head: null,
      last_commit: null,
    })

    expect(choice({ statuses: [unavailable], startPoints: [] })).toEqual({
      available: false,
      reason: 'not a git working tree',
    })
  })

  it('waits for the repository, then for the start points', () => {
    expect(choice({ statuses: null })).toEqual({
      available: false,
      reason: 'Reading the repository…',
    })
    expect(choice({ startPoints: null })).toEqual({
      available: false,
      reason: 'Reading the start points…',
    })
  })

  it('is unavailable, with the failure as its reason, when a read failed', () => {
    expect(choice({ statuses: null, repositoryError: 'Could not read the repository: boom' })).toEqual({
      available: false,
      reason: 'Could not read the repository: boom',
    })
    expect(
      choice({ startPoints: null, startPointsError: 'Could not read the start points: timeout' }),
    ).toEqual({ available: false, reason: 'Could not read the start points: timeout' })
  })

  it('stays unavailable when a refetch failed after a read that listed clean start points', () => {
    expect(choice({ startPointsError: 'Could not read the start points: timeout' })).toEqual({
      available: false,
      reason: 'Could not read the start points: timeout',
    })
  })
})
