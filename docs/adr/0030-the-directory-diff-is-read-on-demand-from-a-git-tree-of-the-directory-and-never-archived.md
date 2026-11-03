# The Directory diff is read on demand from a git tree of the directory and never archived

The session page shows the Directory diff of the session's `cwd`: `git diff` between a base and a tree of the directory's whole working tree as it is now, computed on each read (opening the tab, the window focus, a `live.ts` invalidation, Refresh) and never stored. The base is the merge-base of `HEAD` and the Default branch (ADR 0015), or `HEAD` itself; the user picks, the merge-base is the default. The tree is written by `snapshot_tree` (ADR 0014: a temporary index, objects only, so Uncommitted files and untracked files are in the diff and the user's index, `HEAD` and refs are untouched); the merge-base and the diff are read like the Repository status's reads. The three commands share a 5 s budget, after which git is killed and the tab shows `git timed out after 5 s`. The `cwd` comes from the Archive's session row and the base from a closed enumeration, never a ref or path from the request. The diff observes and never steers: when it cannot be produced (the directory is gone or not in a working tree, `git` missing, no Default branch, no merge-base), the answer is `200` with a reason, never an error.

## Considered Options

1. A pure `git --no-optional-locks diff` with no object written (ADR 0015): rejected because it does not see untracked files, the typical output of a session.
2. Freezing the diff in the Archive when the session ends, as the Step diff: rejected because a session has no reliable end (a session without a Terminal), it needs a migration, and the Archive would grow with no cap, for a view the user wants as "now".
3. Diffing only the session's subdirectory: rejected because a branch and a worktree belong to the whole working tree.
4. Reading the diff against `HEAD` only: rejected because a Session worktree (ADR 0029) is reviewed against the Default branch.
5. A path or ref given by the request: rejected as a way to read any repository on the machine.
6. **Chosen**: on demand, a tree of the whole working tree, two bases, a budget, never archived.

## Consequences

- Each read leaves loose unreferenced objects in `.git/objects` until `git gc` prunes them (as for the Step diff), and re-hashes the tracked files of a large repository.
- It cannot tell what the session changed: a Workflow or another session in the same directory is mixed in, which the panel states.
- A session whose directory is gone has no Directory diff, and nothing recomputes it later.
- Ignored files and files outside the repository are invisible.
- A diff over 5 s is not shown; its files over 400 changed lines start collapsed in the interface, with no byte cap.

Amended by [ADR 0039](0039-a-step-terminal-shows-its-units-step-diff-by-default-the-directory-diff-behind-a-switch-a-launched-sessions-terminal-keeps-the-directory-diff.md): in a Step terminal the Diff tab shows the unit's Step diff by default, this Directory diff behind a switch; the session page and a launched session's Terminal keep it alone.
