---
name: remove-workflow-worktree
description: "Remove the Workflow worktree a workflow ran in, when it is safe (clean, no unreachable commit, never the main repository), with remove-worktree.sh. For the last step of workflows that leave nothing to keep in their worktree, like triage-issue."
disable-model-invocation: true
---

# remove-workflow-worktree

Encordia never removes a Workflow worktree by itself: they pile up on disk.
This skill is the last step of a workflow that leaves nothing in its worktree.

Run, from the directory the step starts in:

```
.agents/skills/remove-workflow-worktree/remove-worktree.sh
```

The script decides: it removes the worktree only when it is a Workflow
worktree (under `workflow-worktrees/`), clean, and without a commit that no
branch or remote holds. In the main repository, or in any other worktree, it
removes nothing and exits `0` (`KEEP`). Do not re-run a check by hand, never
pass `--force`, never remove anything yourself, and run no other command
after the script: the directory you stand in may be gone.

Removing the worktree makes a later Retry, Takeover or Resume of the Workflow
answer `422 directory … does not exist`, and the step diffs read nothing.

## Deliverable

`Statut : OK — worktree supprimé` or `Statut : OK — worktree conservé (<reason>)`
(a `KEEP` is not an error: nothing is lost). When the script exits `1`,
`Statut : BLOQUÉ — <the FAIL line>` **without the deliverable markers**.

`## Vérifications`: the script's lines, verbatim.
