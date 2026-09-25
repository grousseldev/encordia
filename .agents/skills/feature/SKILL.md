---
name: feature
description: "Drive a new vibetrace feature end to end: grill the idea, write a spec issue, split it into tickets, implement ticket by ticket in pedagogical pair mode (TDD, one Rust concept at a time), review, open a PR. Use when the maintainer types /feature <idea> or /feature resume #<spec-issue>."
disable-model-invocation: true
---

# /feature

Orchestrates the whole development loop for one feature. Each phase reuses an
existing skill and ends on a **gate**: stop, summarise, wait for the
maintainer's explicit go. Never skip a gate, never chain two phases silently.

Talk to the maintainer in French (see `CLAUDE.md`). Issues, code, commits and
PRs stay in English.

## Invocation

- `/feature <free-text idea>`: start at phase 0.
- `/feature resume #<N>`: read spec issue #N, its sub-issues and the current
  branch, tell the maintainer which phase and ticket you are at, then continue.

## How to reuse the other skills

Some skills are user-only (`disable-model-invocation`): `to-spec`,
`to-tickets`, `implement`, `grill-with-docs`. You cannot call them with the
Skill tool. **Read their `SKILL.md` under `.agents/skills/<name>/` and follow
it inline**, with the overrides listed below. `grilling`, `domain-modeling`,
`tdd` and `codebase-design` can be called with the Skill tool.

For review, use the `mpck-code-review` skill (same content as
`.agents/skills/code-review`), NOT the built-in `/code-review`.

## Phase 0: Preflight

Check and report in one short list:

- `docs/agents/issue-tracker.md` exists. If not: stop and tell the maintainer
  the skills configuration is missing (see `docs/workflow.md`).
- `grilling`, `domain-modeling`, `tdd` skills are available. If not: stop and
  give the install command from `docs/workflow.md`.
- Working tree clean, on `main`, up to date with `origin/main`.
- `cargo test` passes on `main` (so later failures are ours).

## Phase 1: Grill

Call `grilling` then `domain-modeling` (this is what `grill-with-docs` does).
Also read `docs/besoin-fonctionnel.md` and `docs/architecture.md`: the
feature must fit a milestone or explicitly say it changes the plan.

Grill until these are settled:
- which milestone it belongs to, and what is out of scope
- which `SourceAdapter` / model types are touched
- the test seams (prefer existing ones: the `inspect` CLI output and insta
  snapshots on `fixtures/` are the highest seam today)
- whether a new crate or Rust concept is needed (max one per ticket)

Record new terms in `CONTEXT.md`, decisions in `docs/adr/`.

**Gate 1:** summarise decisions, ask "on passe à la spec ?"

## Phase 2: Spec

Follow `.agents/skills/to-spec/SKILL.md`. Overrides:
- Add a section `## Rust concepts introduced` listing each new concept or
  crate and why it is needed.
- Label the issue `enhancement` + `ready-for-agent`.

**Gate 2:** give the issue link, ask the maintainer to read it on GitHub and
approve or comment.

## Phase 3: Tickets

Follow `.agents/skills/to-tickets/SKILL.md` on the spec issue. Overrides:
- Each ticket introduces **at most one** new Rust concept or crate; name it in
  the ticket body under `**New concept:**`.
- Each ticket must keep `cargo fmt`, clippy and tests green on its own.
- Create tickets as GitHub sub-issues of the spec when possible.

The skill's own quiz step is **Gate 3**.

## Phase 4: Branch

`git switch -c feat/<spec-number>-<slug>` from an up-to-date `main`.

## Phase 5: Implement, one ticket at a time (pair mode)

Follow `.agents/skills/implement/SKILL.md` + the `tdd` skill, with these
overrides. For each frontier ticket (all blockers closed), in order:

1. **Announce**: ticket title, what it delivers, the new Rust concept (if any)
   explained in 3-5 plain French sentences with a tiny example.
2. **Ask who types**: "je code ou tu codes ?". If the maintainer codes, act
   as reviewer and guide: give hints, not the full solution, unless asked.
3. **Red**: write the failing test at an agreed seam, run it, show the
   failure.
4. **Green**: minimal code to pass. Every compiler or clippy error: quote it,
   explain it in plain French, then fix. Respect the `CLAUDE.md` Rust rules
   (owned data, `.clone()` ok, no lifetimes in structs, threads + channels).
5. **Checks**: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test`. If `web/` changed: `npm run lint && npm run build` in `web/`.
   New snapshots: show them and let the maintainer accept with
   `cargo insta review`.
6. **Commit** on the feature branch (Conventional Commits, `Refs #<ticket>`).
7. **Gate 5.n**: recap in French: what changed (files, key functions), the
   concept learned, one question to check understanding (optional to
   answer). Wait for "suivant" before the next ticket.

## Phase 6: Review

Run `mpck-code-review` with fixed point `main` and the spec issue as spec
source. Present both axes. For each finding, propose a fix and ask; apply
only accepted ones, each as its own commit, checks re-run.

**Gate 6:** "on ouvre la PR ?"

## Phase 7: PR

Ask before pushing. Then `git push -u origin HEAD` and `gh pr create` with:
title in Conventional Commits style, body = summary, `Closes #<ticket>` for
each ticket, `Refs #<spec>`, test plan. Bind the PR with the ccd_pr tools and
report CI. The maintainer merges; never enable auto-merge.

## Phase 8: Wrap-up

After merge: if the feature completes a milestone item, propose the
checkbox update in `docs/architecture.md`. Close the spec issue only when all
its tickets are closed, and only after asking.
