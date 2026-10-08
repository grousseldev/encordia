# A step's diff comes from git trees of its working directory, frozen in the Archive

The Step diff of a unit (a step that does not repeat, or an item) is `git diff` between its Diff base and its working directory, as it is now while the unit works (live) or as it was when it stopped working (frozen). The Diff base is a git tree of the unit's directory, uncommitted changes and untracked files included, written just before the unit first starts. Trees are written through a temporary index (`GIT_INDEX_FILE`): vibetrace writes objects only, never a ref, the user's index, `HEAD`, the stash or a file. When the unit stops working (its process exits, "Step done", a Stop, `serve`'s shutdown or the startup stop, and before an item is merged), the diff text is stored in the Archive in the same write as the status change, so it survives `git gc`, the removal of an item worktree and the repository itself. The window is net per unit across all its sessions: the base is taken again only when the unit's work is thrown away (a parallel item's renewed worktree), so a refused gate, a takeover and a retry in the workflow's directory keep it. The diff observes and never steers: a failure (no repository, `git` missing, a base pruned) is a recorded reason shown in the tab, never a refusal or a failure of the unit, a launch, a retry or a resume. Git's raw text is stored, and one pure function in `vibetrace-core` parses it for live and frozen diffs.

## Considered Options

1. Rebuild the diff from tool calls (milestone 3c): exact attribution per session, but blind to Bash (formatters, generators, lockfiles) and to the user's own edits; oh-my-pi's `write` has no "before" and Claude Code's `Edit` gives only fragments.
2. Diff against `HEAD` only: what was uncommitted when the step started would count as the step's changes, and a step that commits would still mix in what came before it.
3. Tree snapshots kept by `refs/vibetrace/...`: the refs would be visible in the user's repository and pushed by `git push --mirror`.
4. One diff per session: it needs storage per `workflow_sessions` row and a more complex interface, for a view the user reads as one net effect.
5. Refusing non-git projects at launch, like `parallel_refusal`: a diff that only observes does not justify refusing a workflow that runs fine without it.
6. Storing the parsed diff as JSON: a later fix of the parser would need a migration of the stored rows.
7. **Chosen**: tree snapshots written through a temporary index plus the frozen raw text, net per unit, observation only.

## Consequences

- The diff is complete on the project: commits, Bash and the user's own edits included.
- It is exact for units alone in their directory (sequential steps, parallel items). It may mix changes when independent steps share the workflow's directory: the overlap warning shows it, it does not solve it (a worktree per step stays an open question of milestone 6).
- Edits the user makes in their IDE during a unit working in the workflow's directory count as the unit's.
- Ignored files and files outside the repository are invisible.
- Each live request and each freeze leaves loose unreferenced objects in `.git/objects` (as `git stash create` does) until `git gc` prunes them; a live unit older than `gc.pruneExpire` may lose its base, which is recorded as a reason when it is frozen.
- A live tree re-hashes the tracked files of a large repository at each request.
- The Archive grows with every frozen diff, with no cap.
- Workflows launched before milestone 6e have no diff: the tab says so, nothing is recomputed.
- Milestone 3c stays the place for per-agent diffs of any session.
