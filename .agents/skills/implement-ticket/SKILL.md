---
name: implement-ticket
description: "Implement one GitHub issue (a ticket, a bug, a small spec) autonomously on the current branch: red then green at the agreed seam, checks green, commits that close the issue, a short recap. Used by the implement and fix steps of this repository's workflows, with the tdd and project-checks skills."
disable-model-invocation: true
---

# implement-ticket

You implement one issue, alone, on the current branch. The step's prompt says
which issue and which seam source. The `tdd` skill is your reference for what
a good test is and for its anti-patterns; this skill overrides its "confirm
the seams with the user": nobody answers you.

## Procedure

1. **Read** the issue with `gh issue view <n> --comments`. For a ticket, also
   read its parent spec (the "Parent" section): its Testing Decisions name
   the seams, its Documentation changes name the docs to write.
2. **Seam.** Use the seam the spec or the diagnosis names. If none fits, take
   the highest existing seam (the model's insta YAML snapshot of
   `parse_session`, the API seam's `fixture_cases` on `fixtures/`, the
   Workflow `seam_tests`) and list it under `## Décisions prises seul`.
3. **Red.** Write one failing test at that seam for the first acceptance
   criterion. Run that test only, and keep its failure message.
4. **Green.** Write the minimal code that makes it pass, following the
   `CLAUDE.md` Rust rules. Then the next criterion: one test, one minimal
   change, until every criterion is covered. No refactor beyond what the
   change needs: the review comes next.
5. **Nothing to pin** (a style, a rendering, a template, a wording): write no
   test, say why in `## Tests`, and give the manual check that shows it.
6. **Docs.** Apply the spec's Documentation changes (`CONTEXT.md`,
   `docs/adr/`, `docs/agents/commands-reference.md`, `README.md`) and update
   any doc your change makes stale. Never tick or edit `docs/roadmap.md`:
   the maintainer decides what it says, from the wrap-up's proposal.
7. **Checks.** Run the `project-checks` script with `--fix` and handle its
   notes. Do not commit until it says `all checks pass`.
8. **Commit** on the current branch: Conventional Commits, in English, one
   commit per coherent change (tests with the code they pin), and the footer
   `Closes #<n>` on the last one. Never push, never switch branches, never
   run a code review: the workflow has its own review step. After the last
   commit, run the script once more: it answers at once (`reused`), and its
   `RESULT` line, now `clean`, gives the checks line of your deliverable.

If the issue cannot be implemented as written (a contradiction, a missing
decision that changes the behaviour, a red base), stop before committing and
answer `Statut : BLOQUÉ` with the question the maintainer must settle.

## Economy

- `git diff --stat` first, then read line ranges (`sed -n`), not whole files
  or diffs.
- Read `CLAUDE.md` once, unless it is already loaded; do not reread it.
- `gh issue view <n> --json title,body,comments`, not the full view.
- Run `check.sh` without `| tail`: its output is bounded.

## Deliverable

At most 25 lines. Sections, in this order:

```
Statut : OK — #425 implémenté en 2 commits
## Commits
- `a1b2c3d` feat(core): read the end of an Agent turn from Claude Code sessions
- `d4e5f6a` docs: add Agent turn to the commands reference
## Changements
- `crates/encordia-core/src/claude_code.rs` : `parse_turn_end`, nouvelle variante `TurnEnd`
- `docs/agents/commands-reference.md` : section Agent turn
## Tests
- Rouge : `turn_end_is_read_from_a_claude_code_session` échouait (`left: None, right: Some(TurnEnd)`)
- Checks : PASS (fmt, clippy, test) sur `d4e5f6a`
## Snapshots acceptés
- `crates/encordia-core/tests/snapshots/model__claude_code_turns.snap` : un `turn_end` par tour
## Décisions prises seul
- Seam : snapshot YAML de `parse_session`, la spec n'en nomme pas pour ce ticket.
```

`## Snapshots acceptés` holds `Aucun.` when there is none;
`## Décisions prises seul` appears only when you decided something alone.
