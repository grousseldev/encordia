---
name: open-pr
description: "Open the pull request of a vibetrace workflow branch: show the plan, wait for the maintainer's go, linearize on origin/main, push, create the PR with a fixed English body, report CI and mergeability. Used by the pr step of this repository's workflows."
disable-model-invocation: true
---

# open-pr

The step's prompt gives the issues the PR closes or refers to. The test plan
is the manual checklist of the review deliverable.

## Procedure

1. **Plan, then wait.** Show the maintainer, in one message: the branch, the
   commits (`git log --oneline origin/main..HEAD`), the PR title and the PR
   body you will use. Ask for the go to push. Push nothing before it.
2. **Linearize.** GitHub's rebase merge drops merge commits and replays the
   commits one by one, so a branch with merge commits (parallel items are
   merged with `--no-ff`) or behind `origin/main` must be rebased:
   - `git fetch origin`, note `git rev-parse HEAD`.
   - If `git rev-list --merges origin/main..HEAD` is empty and
     `git merge-base --is-ancestor origin/main HEAD` succeeds, skip to step 3.
   - Otherwise `git rebase origin/main`, and resolve every conflict by keeping
     the intent of both sides. Then `git diff <noted sha> HEAD`: when it is
     not empty, run the `project-checks` script (without `--fix`) and stop on
     a failure.
3. **Push.** `git push -u origin HEAD`. When the branch is already on origin
   and the push is refused, use `git push --force-with-lease` only after the
   maintainer's explicit go for it.
4. **PR.** `gh pr create --title "<title>" --body-file <file>`:
   - Title: Conventional Commits, in English, without the issue number.
   - Body, in English, in this shape (write it to a temporary file):

     ```
     ## Summary
     <2 to 4 lines: what changes for the user, and why>

     ## Changes
     - <one line per notable change>

     Closes #<n>
     Refs #<spec>

     ## Test plan
     - [ ] <each manual check of the review, translated to English>
     ```

     `Closes` once per issue the prompt names; `Refs` only when it names a
     spec that the PR does not close.
5. **CI.** `gh pr checks <n> --watch`, then
   `gh pr view <n> --json mergeable,mergeStateStatus`. Never merge, never
   enable auto-merge: the maintainer merges.

## Deliverable

```
Statut : OK — PR ouverte, CI verte
## PR
#432 https://github.com/grousseldev/vibetrace/pull/432
## Branche
`feat/424-interactive-unit-agent-turn`, rebasée sur `origin/main` (`3c4d5e6`)
## CI
- PASS rust
- PASS web
## Fusionnable
oui
```

When CI fails, the status is `BLOQUÉ` and `## CI` names the failing job and
its first error line.
