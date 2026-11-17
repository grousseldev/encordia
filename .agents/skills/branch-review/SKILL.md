---
name: branch-review
description: "Review a vibetrace workflow branch with the maintainer: run the code-review skill against origin/main, put each finding to the maintainer with a proposed fix, apply the accepted ones as separate commits, then give a short manual test checklist. Used by the review step of this repository's workflows."
disable-model-invocation: true
---

# branch-review

An interactive review of the whole branch. The step's prompt gives the spec
source (an issue) and the size of the manual checklist.

## Procedure

1. **Review.** Read the issue once (`gh issue view <n> --comments`; for a
   feature, its tickets too) and save it once, with the diff:
   `gh issue view <n> --comments > "$TMPDIR/review-issue.md"` and
   `git diff origin/main...HEAD > "$TMPDIR/review.diff"`. Then follow the
   `code-review` skill with the fixed point `origin/main`, the issue as the
   spec source, and give both sub-agents the paths of these two files. Do not
   fetch the issue or the diff again. You judge: leave the searching to the
   sub-agents. The Standards sub-agent also lists the words `CLAUDE.md` and
   `CONTEXT.md` forbid and greps the added lines of the diff for each one.
2. **Findings.** Number them per axis: `S1, S2…` for Standards, `P1, P2…` for
   Spec. Show them to the maintainer in one message, as one table per axis:
   the finding in one line, the quoted rule or spec line, the fix you propose,
   and your recommendation (`appliquer`, `ignorer` or `issue de suivi`).
   Then wait for the answer.
3. **Fixes.** Apply only the accepted findings, one commit each
   (Conventional Commits, in English, the finding id in the body). Do not
   write them yourself: your context is large and costs the most. Give the
   accepted findings, with their proposed fixes, to one `general` sub-agent on
   a cheaper model (Sonnet 5.5), which applies them one commit each and runs
   `cargo fmt` and the tests it touches. Then read the diff of its commits
   (`git diff <before>..HEAD`) and send back what is wrong. Only after the
   last commit, run the `project-checks` script with `--fix` (it answers at
   once when no fix was applied); fix, commit and re-run until it passes on a
   `clean` tree. The checks line of your deliverable comes from that last
   run. A follow-up issue is created only when the maintainer asks for it, in
   English, labelled `needs-triage`.
4. **Manual checklist.** Give the number of steps the prompt says, a few
   minutes in total: the nominal path first, then at most two cheap edge
   cases. Each step is one copy-pastable action and its expected result:
   `cargo run -- …` on a file in `fixtures/` or on the maintainer's own
   sessions, or `cd web && npm run dev` (with `VIBETRACE_TOKEN`), the page to
   open and what to click. When the step runs in a worktree, start with the
   `cd` to it. Leave out what is costly by hand (races, long `--watch` runs)
   and say in one line that the tests cover it. With no visible surface, give
   the one command that shows the behaviour is unchanged.
5. **Failed manual check.** If the maintainer reports one, treat it as a new
   finding: propose the fix, commit it once accepted, re-run the checks,
   update the checklist.

## Deliverable

At most 40 lines, given once the maintainer has the checklist and says the
review is finished. Sections, in this order:

```
Statut : OK — 4 corrections appliquées, 2 refusées
## Constats
| # | Constat | Décision | Commit |
|---|---|---|---|
| S1 | fixture nommée `WATCHER`, terme interdit par `CLAUDE.md` | appliqué | `ff986fd` |
| S2 | `next_due` prend 7 paramètres | refusé | |
| P1 | la spec veut un seed « through the writer » | appliqué | `a17c2e0` |
| P2 | drapeau « in progress » resté après un arrêt de `serve` | issue de suivi #431 | |
## Checks
Checks : PASS (fmt, clippy, test, web) sur `c41d2e9`, flaky : `api::tests::a_429_with_retry_after_keeps_the_last_measurement_and_no_call_is_made_before_the_delay`
## Tests manuels
1. `cargo run -- serve` puis ouvrir http://127.0.0.1:4317/triggers — Attendu : la ligne du trigger montre « Last check ».
2. …
```
