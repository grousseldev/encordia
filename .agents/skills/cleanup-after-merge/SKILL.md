---
name: cleanup-after-merge
description: "Bring the repository back to main once an Encordia workflow's PR is merged (worktree, local and remote branch, main up to date) with cleanup.sh, asking the maintainer before each destructive action. Used by the cleanup and wrap-up steps of this repository's workflows."
disable-model-invocation: true
---

# cleanup-after-merge

The PR number and the branch are in the previous deliverables. The script
handles both cases: the work was done in the main repository, or in a linked
worktree (a Workflow worktree). In a linked worktree, the main repository is
the maintainer's own checkout: when it is on another branch, the script
leaves it there and updates `main` without checking it out.

## Procedure

1. **Plan.** `.agents/skills/cleanup-after-merge/cleanup.sh plan <branch> <pr>`
   changes nothing. Exit code `3`: the PR is not merged. Tell the maintainer
   and wait; run the plan again when he says it is merged.
2. **Ask, in one message**, only the questions the plan raises, each with
   your recommendation:
   - in a worktree: remove it? (`--remove-worktree`; with leftover files,
     show them and ask for `--force-worktree`);
   - the remote branch still exists: delete it? (`--delete-remote`).
3. **Apply.** `cleanup.sh apply <branch> <pr>` with the approved flags.
   When it reports `local-branch: … not fully merged` (a rebased or squashed
   PR), ask before re-running it with `--force-branch` added.
4. Do what the step's prompt adds (issue state, roadmap), then the
   deliverable.

Never run the git commands of the script by hand, and never pass a flag the
maintainer did not approve.

## Deliverable

```
Statut : OK — dépôt revenu sur main
## Nettoyé
- worktree : supprimé `/…/workflow-worktrees/3/20261112-074627-a3f9`
- branche locale : `fix/431-trigger-flag` supprimée (forcée, PR rebasée)
- branche distante : déjà supprimée par GitHub
## Issues
- #431 : fermée par la PR
## État final
`## main...origin/main`, propre, `main` à `4323bde`
```

When the main repository was left on the maintainer's branch, `## État final`
says so: ``dépôt principal laissé sur `chore/x`, propre, `main` à `4323bde` ``.

`## Nettoyé` keeps its three lines (write `aucun` or `conservé` when nothing
was done). The step's prompt may add sections after `## Issues`.
