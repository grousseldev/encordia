---
name: preflight
description: "Check that the repository is ready for an Encordia workflow (issue tracker doc, gh authenticated, clean tree at origin/main, tests green) by running preflight.sh, and report it in a fixed shape. Used by the preflight step of this repository's workflows."
disable-model-invocation: true
---

# preflight

Run, from the repository root, the command the step's prompt gives:

```
.agents/skills/preflight/preflight.sh            # without the tests
.agents/skills/preflight/preflight.sh --tests    # with the project checks on the base, skipped when the CI workflow (ci.yml) succeeded on HEAD
```

The script prints one line per check (`- PASS <check>: <detail>` or
`- FAIL <check>: <detail>`), then `RESULT: …`. It exits `0` when every check
passes, `1` otherwise. It changes nothing in the working tree; its only write
is `git fetch origin main`. A detached HEAD is fine: a Workflow started in a
new worktree is detached at its start commit.

Do not re-run a check by hand, do not try to fix a failure, do not add checks:
report what the script says. The skills of the steps need no check: encordia
refuses the launch when one is missing. If the script cannot run, answer
`Statut : BLOQUÉ` with the error.

## Deliverable

Sections, in this order:

- `## Vérifications`: the script's check lines, verbatim, in its order.
- `## Corrections`: for each `FAIL`, one line with the command or action that
  fixes it (`git stash`, `git pull --ff-only`, the failing tests to look at).
  `Aucun.` when everything passes.

Status: `OK — toutes les vérifications passent` or
`BLOQUÉ — <n> vérification(s) en échec`. When the script exits `1`, give the
`BLOQUÉ` answer **without the `<deliverable>` markers** (`workflow-step`):
the step fails and the Workflow does not start from a bad state.

Example:

```
Statut : BLOQUÉ — 1 vérification en échec
## Vérifications
- PASS issue-tracker: docs/agents/issue-tracker.md present
- PASS gh: authenticated as grousseldev
- FAIL clean-tree: 2 changed or untracked file(s): web/src/App.tsx, notes.md (commit, stash or discard them)
- PASS on-main: branch main
- PASS up-to-date: HEAD = origin/main (58cf40d)
- PASS checks: all checks pass on abc1234 (clean), reused: this exact code already passed
## Corrections
- clean-tree : `git stash -u` ou committer les deux fichiers, puis relancer le workflow.
```
