# A parallel item whose merge conflicts is resolved once by its own session in the background, then merged again

Items of a parallel step run at the same time and often touch the same files, so the second or third merge regularly conflicts. [ADR 0013](0013-parallel-items-run-in-their-own-git-worktree-merged-by-vibetrace.md) fails the item with `merge conflict: <files>` and leaves the way out to the user (Takeover, then "Step done"), which makes every conflict wait for them, sometimes for hours, although the agent that wrote the item's code is the best placed to resolve it and the steps are always the same. This ADR amends ADR 0013 and extends [ADR 0019](0019-active-time-comes-from-the-sessions-activity-intervals-the-causes-of-waiting-time-come-from-a-status-history-written-by-the-engine.md).

## Decision

- On a `merge conflict` of an autonomous item of a parallel step (at the end of its process when its step has no gate, or after the Approve of a gated one), vibetrace resumes the item's session, never a fork, in the item's kept worktree, with the step's own Source, model, Effort and Permissions, on a fixed instruction naming the sha of the Workflow directory's `HEAD` at the conflict and the conflicting files: merge that commit into your branch, resolve the conflicts keeping the intent of both sides, commit the merge, do not switch branches, do not push, no deliverable is needed.
- It then checks the result, in this order (exit code `0`, nothing uncommitted in the worktree, the sha an ancestor of the item's branch) and merges the item again with `--no-ff`, as for any parallel item.
- One resolution per conflict, no Gate, no Marked reply: the item stays `running` throughout, with a `resolving` state in the Status history, and a gated item is not asked its Gate again. If the merge conflicts again after the resolution, or any check fails, the item fails with a reason that says so, and Takeover and Retry apply as today.
- The sha and the conflicting files are kept in the Archive (schema v15: `workflow_items.conflict_commit` and `conflict_files`, nullable text, user data), also after the item is done, so the item stays visibly resolved.
- The resolution's LLM calls are rework: `stats::rework_since` takes the start of a `resolving` interval as a third starting point, and a `conflict_resolutions` counter, the number of `resolving` intervals, sits next to failures, Retries, Takeovers and gate refusals.
- A Resume of an item stopped during its resolution merges it again in its kept worktree (`ResumeAction::MergeAgain`) instead of throwing the worktree away; a conflict at that merge starts a new resolution.
- The other merge failures (uncommitted changes in the item's worktree or in the Workflow's directory, any other git error), interactive items and taken-over items keep ADR 0013's behaviour. There is no template field and no `serve` option: it is always on.

## Considered Options

- Keep the failure and the manual path (Takeover): today's behaviour, which needs the user at each conflict.
- Resolve with a new session rather than the item's: it would lose the context of the work.
- Force `permissions: all` for the resolution: more rights than the reviewed template grants.
- A Workflow branch rather than a sha: it does not exist on a detached `HEAD`, and `HEAD` moves during the resolution.
- A new Step status `resolving`: every derived rule would change.
- A plain `running` state: an Approve followed by `running` would be counted as a gate refusal.
- Require a Marked reply: one more failure, for nothing.
- Ask the Gate again: the user would again have something to do.
- N attempts, or no limit: unbounded spending.
- A template field `on_conflict`: postponed.

## Consequences

- Existing Workflows change behaviour and spend tokens without asking; this spending is visible in the Rework cost and the `conflict_resolutions` counter.
- Code changed after an Approve is merged without review; the sha, the files and the merge commit stay visible.
- Committed conflict markers are not detected.
- The item's Step diff does not show the resolution.
- Resume of an item stopped during its resolution merges again instead of throwing the worktree away.
- vibetrace still never commits itself: the item's session commits on its own branch.
