# A Workflow can run in its own Workflow worktree, created detached at a clean Start point read on demand, which encordia never merges or removes

A Workflow runs in the directory the user picks in the Run box, so it shares it with whatever else uses it: the user's edits, a Launched session, another Workflow, what an earlier Workflow left behind. The repository's templates start by switching to an up-to-date `main` and creating their branch, so a Workflow launched at the root moves the root's `HEAD`, and two Workflows cannot run side by side.

The Workflow worktree is created at launch, on request (a Run box choice, "New Workflow worktree", never a template field), from the project's root, with `git worktree add --detach`, at a Start point the user picks from a list read on demand: the Default branch (always clean, as of the last fetch), or a Clean branch (a local branch whose upstream exists, that is neither ahead of nor behind it, and whose checked-out directory, if any, has no Uncommitted file). A branch that is not clean stays in the list, greyed out, with its reason.

It lives in `<data dir>/encordia/workflow-worktrees/<project id>/<YYYYMMDD-HHMMSS>-<4 hex>`, a path encordia builds, and is listed with the project's worktrees (ADR 0029), so the user can open a session in it, read its Repository status or launch another Workflow there. encordia never merges or removes it, whatever the Workflow becomes, except to undo a launch that fails right after creating it. It creates no branch: the template's first git step creates the dev branch (`git switch -c …`) and the PR is opened from that worktree. The Item worktrees (ADR 0013) are unchanged: each starts from the `HEAD` of the Workflow's directory, here the Workflow worktree, and is merged into it, so the project's root is never touched. The Start point and its commit are recorded in the Archive (schema v17).

## Considered Options

1. A template field asking for isolation: rejected because isolation depends on the local situation (is the root busy?), not on the team's policy.
2. Always isolate: rejected because it would change every existing Workflow.
3. Start from the root's `HEAD`: rejected for ADR 0029's reason, the root holds whatever earlier workflows left there.
4. A branch named by encordia, `encordia/workflow/<slug>`: rejected because it leaves a branch nobody uses; `encordia/<workflow id>` is impossible besides, git refuses it next to the item branches `encordia/<workflow id>/<item id>`.
5. A branch name typed in the Run box: rejected because it is a second mechanism competing with the templates' `branch` step.
6. Remove the worktree at `done`: rejected because there is no merge target, and its commits may exist nowhere else.
7. Recreate a worktree that is gone: rejected because a session never resumes anywhere but where its work is.
8. Item worktrees inside the Workflow worktree's directory: rejected because the agents would see untracked folders and copies of the code.
9. Name the worktree after the Workflow id: rejected because the id is a SQLite rowid that `CreateWorkflow` assigns once it knows the `cwd`.
10. Fetch before listing the Start points: rejected because it is against ADR 0015 (network access, credentials).
11. **Chosen**: a detached worktree at a clean Start point, never merged or removed by encordia.

## Consequences

- encordia writes one more worktree, without a branch, into the user's repository. ADR 0015 still holds for the Repository status and the Start points, which only read.
- Workflow worktrees pile up on disk until the user removes them, with `git worktree remove` or, since ADR 0041, from the Repository section, when their work is safe to drop.
- Amended by ADR 0041: the user may ask encordia to remove this worktree (Worktree removal); encordia still never removes it on its own.
- A commit on a detached `HEAD` is possible when the template creates no branch; it is kept, since the worktree is never removed, and the Repository section shows it.
- While the worktree is on the dev branch, that branch cannot be checked out at the root.
- Templates must create their branch and must not switch to `main` inside a linked worktree (`main` is checked out at the root): the `branch` step of `feature-impl`, `improvement` and `bugfix` creates it from the current `HEAD`, and the cleanup steps of `improvement` and `bugfix` detach and delete the branch inside a linked worktree.
- The Archive moves to schema v17 (`workflows.start_ref`, `workflows.start_commit`).
- "Clean" is as of the last fetch; the first build in a fresh worktree starts from scratch (no `target/`, `node_modules`, local settings); `--max-parallel-items` stays global across Workflows.
- A Retry, a Takeover or a Resume of a Workflow whose worktree is gone is refused with `directory <path> does not exist`.
- Consistent with ADRs 0013, 0015, 0029 and 0031; amends none of them.
- Amended by ADR 0061: a Workflow can also start at a template's Start ref, and Encordia removes the Workflow worktree on its own at `done` and `cancelled` when nothing can be lost (Worktree cleanup); the options "template field" and "removal at `done`" are now chosen.
