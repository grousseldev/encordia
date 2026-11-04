import { describe, expect, it } from 'vitest'
import type { WorktreeRemovalBlocker } from '../bindings/WorktreeRemovalBlocker'
import type { WorktreeRemovalRefusal } from '../bindings/WorktreeRemovalRefusal'
import { blockerMessages, discardLabel } from './worktreeRemoval'

function blocked(...blockers: WorktreeRemovalBlocker[]): WorktreeRemovalRefusal {
  return { kind: 'blocked', blockers }
}

function discardable(uncommittedFiles: number, unkeptCommits: number): WorktreeRemovalRefusal {
  return { kind: 'discardable', uncommitted_files: uncommittedFiles, unkept_commits: unkeptCommits }
}

describe('discardLabel', () => {
  it('counts the uncommitted files and the commits on no branch', () => {
    expect(discardLabel(discardable(3, 2))).toBe(
      'Discard 3 uncommitted files and 2 commits on no branch',
    )
  })

  it('omits the commits when there are none', () => {
    expect(discardLabel(discardable(3, 0))).toBe('Discard 3 uncommitted files')
  })

  it('omits the files when there are none', () => {
    expect(discardLabel(discardable(0, 4))).toBe('Discard 4 commits on no branch')
  })

  it('uses the singular for one file and for one commit', () => {
    expect(discardLabel(discardable(1, 0))).toBe('Discard 1 uncommitted file')
    expect(discardLabel(discardable(0, 1))).toBe('Discard 1 commit on no branch')
    expect(discardLabel(discardable(1, 1))).toBe(
      'Discard 1 uncommitted file and 1 commit on no branch',
    )
  })

  it('gives no checkbox for a refusal that blocks, even one with blockers of every kind', () => {
    expect(
      discardLabel(
        blocked(
          { kind: 'terminal', terminal_id: 'a' },
          { kind: 'workflow', workflow_id: 3, name: 'deploy', status: 'running' },
          { kind: 'locked', reason: null },
        ),
      ),
    ).toBeNull()
  })
})

describe('blockerMessages of a discardable refusal', () => {
  it('has none, the checkbox says it all', () => {
    expect(blockerMessages(discardable(2, 0))).toEqual([])
  })
})

describe('blockerMessages', () => {
  it('tells to close a Terminal, linking to its screen', () => {
    const messages = blockerMessages(blocked({ kind: 'terminal', terminal_id: 'abc' }))

    expect(messages).toEqual([
      { text: 'A Terminal runs in this worktree: close it first', to: '/terminals/abc' },
    ])
  })

  it('tells to cancel a Workflow, naming it and its status and linking to its page', () => {
    const messages = blockerMessages(
      blocked({ kind: 'workflow', workflow_id: 7, name: 'ship it', status: 'stopped' }),
    )

    expect(messages).toEqual([
      {
        text: 'Workflow ship it is stopped in this worktree: cancel it first',
        to: '/workflows/7',
      },
    ])
  })

  it('tells how to unlock a locked worktree, with its reason', () => {
    const messages = blockerMessages(blocked({ kind: 'locked', reason: 'on a USB drive' }))

    expect(messages).toEqual([
      {
        text: 'This worktree is locked (on a USB drive): unlock it with `git worktree unlock`',
        to: null,
      },
    ])
  })

  it('tells how to unlock a locked worktree that has no reason', () => {
    const messages = blockerMessages(blocked({ kind: 'locked', reason: null }))

    expect(messages).toEqual([
      { text: 'This worktree is locked: unlock it with `git worktree unlock`', to: null },
    ])
  })

  it('gives one message per blocker, all at once and in the server order', () => {
    const messages = blockerMessages(
      blocked(
        { kind: 'terminal', terminal_id: 'a' },
        { kind: 'terminal', terminal_id: 'b' },
        { kind: 'workflow', workflow_id: 3, name: 'deploy', status: 'running' },
        { kind: 'locked', reason: null },
      ),
    )

    expect(messages.map((message) => message.to)).toEqual([
      '/terminals/a',
      '/terminals/b',
      '/workflows/3',
      null,
    ])
  })
})
