import { describe, expect, it } from 'vitest'
import type { WorktreeRemovalBlocker } from '../bindings/WorktreeRemovalBlocker'
import type { WorktreeRemovalRefusal } from '../bindings/WorktreeRemovalRefusal'
import { blockerMessages } from './worktreeRemoval'

function blocked(...blockers: WorktreeRemovalBlocker[]): WorktreeRemovalRefusal {
  return { kind: 'blocked', blockers }
}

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
