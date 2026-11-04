// What the Remove worktree dialog says of a refusal that blocks (milestone 6n,
// ADR 0041, spec #372, ticket #382): one message per blocker, all at once,
// each with a link to what the user must close or cancel. These refusals are
// never forced: the dialog offers no checkbox for them.

import type { WorktreeRemovalBlocker } from '../bindings/WorktreeRemovalBlocker'
import type { WorktreeRemovalRefusal } from '../bindings/WorktreeRemovalRefusal'

export interface BlockerMessage {
  text: string
  /** The page that lets the user lift the blocker, if there is one. */
  to: string | null
}

function blockerMessage(blocker: WorktreeRemovalBlocker): BlockerMessage {
  switch (blocker.kind) {
    case 'terminal':
      return {
        text: 'A Terminal runs in this worktree: close it first',
        to: `/terminals/${blocker.terminal_id}`,
      }
    case 'workflow':
      return {
        text: `Workflow ${blocker.name} is ${blocker.status} in this worktree: cancel it first`,
        to: `/workflows/${blocker.workflow_id}`,
      }
    case 'locked': {
      const lock = blocker.reason === null ? 'locked' : `locked (${blocker.reason})`
      return {
        text: `This worktree is ${lock}: unlock it with \`git worktree unlock\``,
        to: null,
      }
    }
  }
}

/** The messages of a refusal's blockers, in the server's order. */
export function blockerMessages(refusal: WorktreeRemovalRefusal): BlockerMessage[] {
  return refusal.blockers.map(blockerMessage)
}
