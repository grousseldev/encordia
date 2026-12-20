# A template may name its Start ref, Encordia fetches it at launch and cleans up its Workflow worktrees

Spec #636. A workflow that must work on a given branch (for example the source branch of a merge request a Trigger found) could not say so: the Run box and the Arming dialog only offered a Start point chosen by the user (ADR 0032), and Encordia never fetched (ADR 0015), so a remote branch was as fresh as the last manual `git fetch`. Templates worked around it with an agent `checkout` step, which the sandbox may refuse (it cannot write under `.claude/`), and with clean-up steps at the end. Workflow worktrees also piled up: ADR 0032 never removed them, even at `done`.

## Decision

- **`start_from` forces a Workflow worktree at the Start ref.** A template may declare a top-level `start_from` (string) built only from `{{id}}` markers of its `inputs`, substituted once at launch. A Workflow of such a template always runs in a Workflow worktree created detached at the commit the Start ref resolves to (`git rev-parse --verify --end-of-options <ref>^{commit}`, any ref git resolves). The launch takes no place (a body that gives one is `400`); the Run box and the Arming dialog show "Workflow worktree from `<start_from>`". The resolved commit is recorded as the Start point (`start_ref`, `start_commit`).
- **A targeted fetch at launch.** When the substituted ref is `<remote>/<branch>` and `<remote>` is a name of `git remote` (the longest match wins), Encordia runs `git fetch <remote> <branch>` with `GIT_TERMINAL_PROMPT=0`, killed after 60 s. Nothing else is fetched; a tag or a SHA needs no network. A failed fetch is `409 fetch <remote> <branch> failed: …`, an unresolved ref `409 unknown ref <ref>`, an empty ref or one starting with `-` is `400`; all before anything is written. For a Trigger, such a launch is a `refused` Firing, recorded once per reason, that keeps its Occurrence key, so every Trigger check retries it.
- **A Worktree cleanup at `done` and `cancelled`.** For every Workflow that has a Workflow worktree (from `start_from` or from the Run box), Encordia removes the worktree on its own when the Workflow becomes `done`, and when it is cancelled once its running step has stopped. It reuses the checks of ADR 0041 (a running Terminal or another Workflow in progress, a lock, Uncommitted files untracked included, commits no branch keeps), never passes `--force`, and never deletes a branch. The result, `removed` or `kept: <reason>`, is recorded in `workflows.worktree_cleanup` and shown in the Workflow header. A git error during the cleanup is a `kept: <error>`; it never changes the Workflow's status. Never at `failed` or `stopped`.
- **Amends** ADR 0015 (a fetch is allowed at launch, still never during a read) and ADR 0032 (its considered options "template field" and "removal at `done`" are now chosen, and "encordia never removes it" no longer holds). Their status lines say so.

## Considered Options

1. A free Start point in the Run box only: nothing for Triggers.
2. An Occurrence marker in the place chosen at Arming: a second mechanism next to the template.
3. A sandboxed agent step that switches branch: the sandbox refuses writes under `.claude/`.
4. No fetch, an unknown ref refused: a stale ref from the Run box.
5. Fall back to the local ref with a Step warning: a misleading review.
6. A cleanup opt-in per template: every template would have to remember it.
7. **Chosen**: `start_from` in the template, a targeted fetch, a cleanup for every Workflow worktree.

## Consequences

- Network access with the user's credentials at launch, bounded to one branch and 60 s.
- After a Worktree cleanup, step sessions of the Workflow can no longer be resumed (`directory <path> does not exist`), `cancelled` included (amends ADR 0021).
- Templates no longer need a `checkout` step or clean-up steps.
- A template that gains `start_from` changes its text, so an armed Trigger becomes "needs review".
- Archive schema v22: `workflows.worktree_cleanup`, nullable text, user data `rebuild_derived` never touches.
- Out of scope: fork branches, reusing an existing Workflow worktree, fetching during reads, fetching a ref that is not `<remote>/<branch>`.
