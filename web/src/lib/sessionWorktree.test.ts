import { describe, expect, it } from 'vitest'
import { repositoryStatus } from '../test-data'
import { newSessionRequest, sessionWorktreeChoice, NEW_SESSION_WORKTREE } from './sessionWorktree'

const origin = { ref: 'origin/main', ahead: 0, behind: 0 }

describe('sessionWorktreeChoice', () => {
  it("starts from the root's Default branch", () => {
    const root = repositoryStatus({ default_branch: origin })

    expect(sessionWorktreeChoice([root, repositoryStatus({ name: 'feat-x' })], null)).toEqual({
      available: true,
      ref: 'origin/main',
    })
  })

  it("reads the root's status only, the first", () => {
    const root = repositoryStatus({ default_branch: null })
    const worktree = repositoryStatus({ name: 'feat-x', default_branch: origin })

    expect(sessionWorktreeChoice([root, worktree], null).available).toBe(false)
  })

  it("gives the root's own reason when it is unavailable (no repository, git missing)", () => {
    const root = repositoryStatus({
      state: 'unavailable',
      reason: 'no git repository',
      head: null,
      last_commit: null,
    })

    expect(sessionWorktreeChoice([root], null)).toEqual({
      available: false,
      reason: 'no git repository',
    })
  })

  it('states a missing Default branch', () => {
    const choice = sessionWorktreeChoice([repositoryStatus({ default_branch: null })], null)

    expect(choice.available).toBe(false)
    if (!choice.available) expect(choice.reason).toContain('Default branch')
  })

  it('waits for the first read', () => {
    expect(sessionWorktreeChoice(null, null)).toEqual({
      available: false,
      reason: 'Reading the repository…',
    })
  })

  it('is unavailable when the repository could not be read', () => {
    expect(sessionWorktreeChoice(null, 'Could not read the repository: boom')).toEqual({
      available: false,
      reason: 'Could not read the repository: boom',
    })
  })
})

describe('newSessionRequest', () => {
  const base = { source: 'claude-code' as const, model: ' opus ', name: ' spike ' }

  it('launches in the chosen directory, trimming the optional fields', () => {
    expect(
      newSessionRequest({ ...base, place: '/Users/demo/code/my-app', worktreeName: 'ignored' }),
    ).toEqual({ source: 'claude-code', cwd: '/Users/demo/code/my-app', model: 'opus', name: 'spike' })
  })

  it('asks for a new Session worktree, with no cwd', () => {
    const request = newSessionRequest({ ...base, place: NEW_SESSION_WORKTREE, worktreeName: ' fix-login ' })

    expect(request).toEqual({
      source: 'claude-code',
      new_worktree: { name: 'fix-login' },
      model: 'opus',
      name: 'spike',
    })
    expect(request).not.toHaveProperty('cwd')
  })

  it('leaves the worktree name out when blank, and the other optional fields too', () => {
    expect(
      newSessionRequest({ source: 'omp', model: '', name: '  ', place: NEW_SESSION_WORKTREE, worktreeName: '  ' }),
    ).toEqual({ source: 'omp', new_worktree: {} })
  })
})
