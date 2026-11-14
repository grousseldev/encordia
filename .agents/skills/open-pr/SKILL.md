---
name: open-pr
description: "Open the pull request of a vibetrace workflow branch: show the plan, wait for the maintainer's go, linearize on origin/main, run the local checks, push, create the PR with a fixed English body, report the local checks, CI (or that it did not run) and mergeability. Used by the pr step of this repository's workflows."
disable-model-invocation: true
---

# open-pr

The step's prompt gives the issues the PR closes or refers to. The test plan
is the manual checklist of the review deliverable.

GitHub Actions may not run at all (the free tier's quota is often spent): its
jobs then end at once with no step run. The local checks of step 3 are
therefore the reference for "green", whatever CI says, and are always run on
the exact commit that is pushed.

## Procedure

1. **Plan, then wait.** Show the maintainer, in one message: the branch, the
   commits (`git log --oneline origin/main..HEAD`), the PR title and the PR
   body you will use. Ask for the go to push. Push nothing before it.
2. **Linearize.** GitHub's rebase merge drops merge commits and replays the
   commits one by one, so a branch with merge commits (parallel items are
   merged with `--no-ff`) or behind `origin/main` must be rebased:
   - `git fetch origin`.
   - If `git rev-list --merges origin/main..HEAD` is empty and
     `git merge-base --is-ancestor origin/main HEAD` succeeds, skip to step 3.
   - Otherwise `git rebase origin/main`, and resolve every conflict by keeping
     the intent of both sides.
3. **Local checks on the final HEAD.** When the review deliverable's
   `Checks : PASS … sur <sha>` names the current HEAD
   (`git rev-parse --short HEAD`), reuse that result: run nothing. Otherwise
   (a rebase, a commit since, no SHA in the review) run the `project-checks`
   script without `--fix`, once: the items of a parallel step were each
   checked alone, never together. On a failure, stop before pushing and
   answer `Statut : BLOQUÉ` with the failing check. Note the checked SHA and
   whether it was reused.
4. **Push.** `git push -u origin HEAD`. When the branch is already on origin
   and the push is refused, use `git push --force-with-lease` only after the
   maintainer's explicit go for it.
5. **PR.** `gh pr create --title "<title>" --body-file <file>`:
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
     - [x] Local checks on <short sha> (check.sh): fmt, clippy, test[, web]
     - [ ] <each manual check of the review, translated to English>
     ```

     `Closes` once per issue the prompt names; `Refs` only when it names a
     spec that the PR does not close.
6. **CI.** `.agents/skills/open-pr/ci-status.sh <pr>` waits for the runs of
   the pushed commit and prints one line per job (`PASS`, `FAIL`,
   `NOT-STARTED`):
   - exit `0`: CI passed;
   - exit `1`: a job really failed: `Statut : BLOQUÉ`, read its log
     (`gh run view <run> --log-failed`) and give the first error line;
   - exit `3`: CI did not run (no run, or jobs not started). It is not a
     failure: the local checks stand for it. Add one PR comment so the
     reviewer knows:
     `gh pr comment <pr> --body "GitHub Actions did not run (quota). Local checks passed on <short sha>: fmt, clippy, test[, web]."`
7. **Mergeable.** `gh pr view <pr> --json mergeable,mergeStateStatus`.
   Never merge, never enable auto-merge: the maintainer merges.

## Deliverable

```
Statut : OK — PR ouverte, checks locaux verts, CI GitHub non exécutée
## PR
#432 https://github.com/grousseldev/vibetrace/pull/432
## Branche
`feat/424-interactive-unit-agent-turn`, rebasée sur `origin/main` (`3c4d5e6`)
## Checks locaux
Checks : PASS (fmt, clippy, test, web) sur `3c4d5e6`
## CI
Non exécutée (quota GitHub Actions) : rust (ubuntu-latest), rust (macos-latest), web
## Fusionnable
oui
```

When the review's result was reused, `## Checks locaux` says so:
``Checks : PASS (fmt, clippy, test, web) sur `3c4d5e6` (repris de la review)``.
When CI ran, `## CI` holds the script's lines (`- PASS rust (ubuntu-latest)`…).
When a check or a CI job fails, the status is `BLOQUÉ` and the section names
the failing check or job with its first error line.
