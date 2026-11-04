# vibetrace removes a project's worktree on the user's request, never one in use, never discarding work without confirmation

After a Workflow's Cancel, its Workflow worktree stays on disk, as does a Session worktree whose branch is merged, or a worktree the user made with `git worktree add`. ADR 0029 and ADR 0032 say vibetrace never removes them, and the project page has no way to do it: the user opens a terminal, finds the path, and runs `git worktree remove` alone, deciding whether to force without knowing what is lost, and checking by hand that no Terminal or Workflow still runs there.

Each worktree block of the Repository section (Overview tab of the project page) has a "Remove worktree" button (spec #372, milestone 6n). The project's root has none, and neither do the Item worktrees (ADR 0013), which are not in the section. The button opens a confirmation. `POST /api/projects/{id}/worktrees/remove` with `{path, force}` runs `git worktree remove` from the project's root, on a path taken from the project's worktree list (the same list as the Repository section and "New session"), never from the request. The branch is always kept, with its commits.

The server decides, at removal time; the page reads nothing ahead. Its refusals come before anything is written (`WorktreeRemovalRefusal`, the JSON body of the `409`):

- `blocked`, never forced, even with `force: true`: a Terminal still running in the worktree or under it, a Workflow in progress there (`running`, `waiting` or `stopped`: a stopped Workflow's Resume would fail, so it is cancelled first, ADR 0021), or a locked worktree (`git worktree lock`). All the blockers are listed at once. vibetrace never passes `-f -f` and never lifts a lock.
- `discardable`, only when nothing blocks and `force` is false: the Uncommitted files (counted as the Repository status counts them) and, for a detached `HEAD` only, the commits no branch, tag or remote keeps. The dialog then shows an unchecked checkbox "Discard N uncommitted files and M commits on no branch"; the confirm button stays disabled until it is checked, and the second send has `force: true`, which runs `git worktree remove --force`. Ignored files leave with the directory, uncounted, as with `git worktree remove`.

Once the worktree is removed, the project's folder left empty under the Session worktree root or the Workflow worktree root is removed; the parent of a worktree anywhere else is never touched. The Archive does not change: the sessions and Workflows that ran in the worktree keep their page.

## Considered Options

1. Status quo, the user runs `git worktree remove` in a terminal: rejected, too slow for a routine clean-up after a Cancel.
2. Remove automatically at a Workflow's cancel or `done`: rejected for ADR 0029's and 0032's reasons (no merge target, commits that may exist nowhere else).
3. Only the worktrees vibetrace created: rejected, the page shows one list and `git worktree remove` does the same in every case. The protection comes from the refusals, not from the worktree's origin.
4. Always `--force`: rejected, work would be thrown away without saying so.
5. Never force: rejected, a cancelled Workflow often leaves work in progress nobody wants any more.
6. Delete the branch too: rejected, a pushed branch or one with a PR would be lost. Keeping the branch keeps its commits.
7. Allow a `stopped` Workflow in the worktree: rejected, its Resume would fail. It is cancelled first (ADR 0021).
8. Read ahead what would be lost, in `RepositoryStatus` or a read route: rejected, one more git command on every read, and a decision made in two places.
9. **Chosen**: removal on request as above.

## Consequences

- Amends ADR 0029 (Session worktree) and ADR 0032 (Workflow worktree): vibetrace still never removes them on its own, but the user may ask it to.
- Consistent with ADR 0013 (Item worktrees untouched), ADR 0015 (the Repository status stays read-only; this is a new write to the repository, on request, as ADR 0029 already added one) and ADR 0021 (cancel before removing a stopped Workflow's worktree). Web only, as the CLI is frozen (ADR 0024).
- No Archive migration, no SSE event: another tab sees the change at the next live event, on focus or on "Refresh".
- A Retry, a Resume or a Takeover of a Workflow whose worktree was removed answers `directory <path> does not exist`.
- Commits of a detached `HEAD` thrown away after confirmation remain only in the reflog.
- What `force: true` throws away is what is there at removal time, which may differ from the count shown if something changed meanwhile.
- A worktree with submodules is refused by git without `--force`: the answer is a `500` with git's message.
- The Item worktrees of a stopped or cancelled Workflow stay on disk (open question).
