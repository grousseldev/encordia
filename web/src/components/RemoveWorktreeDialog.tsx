// The confirmation of a Worktree removal (milestone 6n, ADR 0041, spec #372),
// opened by a worktree block's "Remove worktree" button. It owns the request:
// the first send is never forced. A refusal that blocks (a Terminal, a
// Workflow in progress, a lock) lists its messages inside, with no checkbox
// since it is never forced, and a refusal in text shows as an error; the
// dialog stays open, so the user can confirm again once they fixed things,
// and closes on a `204` only. Whatever
// the answer, the page's reads of the project (detail, which carries its
// worktrees, Repository status and Start points) are refetched, since a `400`
// means the list the page shows is stale and a `204` that a worktree is gone.
// The dialog is mounted while it is open, so each opening starts afresh.

import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router'
import { projectKeys, removeWorktree } from '../lib/api'
import { blockerMessages } from '../lib/worktreeRemoval'
import { ConfirmDialog } from './ConfirmDialog'

export interface RemoveWorktreeDialogProps {
  /** The numeric id of the project the worktree belongs to. */
  projectId: number
  /** The worktree's name and path, as the Repository section lists them. */
  worktree: { name: string; path: string }
  onClose: () => void
}

export function RemoveWorktreeDialog({ projectId, worktree, onClose }: RemoveWorktreeDialogProps) {
  const queryClient = useQueryClient()
  const remove = useMutation({
    mutationFn: () => removeWorktree(projectId, worktree.path, false),
    onSuccess: (result) => {
      if (result.ok) onClose()
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: projectKeys.detail(String(projectId)) }),
        queryClient.invalidateQueries({ queryKey: projectKeys.repository(projectId) }),
        queryClient.invalidateQueries({ queryKey: projectKeys.startPoints(projectId) }),
      ]),
  })

  let error: string | null = null
  let blockers: ReturnType<typeof blockerMessages> = []
  if (remove.data?.ok === false) {
    if ('refusal' in remove.data) blockers = blockerMessages(remove.data.refusal)
    else error = remove.data.message
  } else if (remove.isError) error = 'Could not remove the worktree. Try again.'

  return (
    <ConfirmDialog
      title={`Remove worktree ${worktree.name}?`}
      message={`${worktree.path} is removed. Its branch is kept with its commits; nothing else is deleted.`}
      confirmLabel="Remove worktree"
      dismissLabel="Keep worktree"
      pendingLabel="Removing…"
      tone="danger"
      pending={remove.isPending}
      error={error}
      onConfirm={() => remove.mutate()}
      onDismiss={onClose}
    >
      {blockers.length > 0 && (
        <ul className="list-disc space-y-1 px-8 pb-3 text-sm text-red-600">
          {blockers.map((blocker, index) => (
            <li key={index}>
              {blocker.to === null ? (
                blocker.text
              ) : (
                <Link to={blocker.to} className="underline">
                  {blocker.text}
                </Link>
              )}
            </li>
          ))}
        </ul>
      )}
    </ConfirmDialog>
  )
}
