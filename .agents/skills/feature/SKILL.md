---
name: feature
description: "Legacy: drive a new vibetrace feature end to end outside vibetrace (grill, spec issue, tickets, TDD implementation, review, PR). Superseded by the feature-spec and feature-impl workflow templates. Use only when the maintainer types /feature <idea> or /feature resume #<spec-issue>."
disable-model-invocation: true
---

# /feature

> **Legacy.** The reference loop is now the vibetrace templates
> `.vibetrace/workflows/feature-spec.yaml` then `feature-impl.yaml` (see
> `docs/workflow.md`), whose steps share the skills `workflow-step`,
> `preflight`, `implement-ticket`, `branch-review`, `open-pr` and
> `cleanup-after-merge`. This skill is kept as is and no longer updated: it
> differs from the templates (for instance `Refs #<ticket>` here, `Closes`
> there). When the maintainer runs it, say so in one line first, then follow
> it.

Orchestrates the whole development loop for one feature. Each phase reuses an
existing skill and ends on a **gate**: stop, summarise, wait for the
maintainer's explicit go. Never skip a gate, never chain two phases silently.

Talk to the maintainer in French (see `CLAUDE.md`). Issues, code, commits and
PRs stay in English.

## Invocation

- `/feature <free-text idea>`: start at phase 0.
- `/feature resume #<N>`: read spec issue #N, its sub-issues and the current
  branch, tell the maintainer which phase and ticket you are at, then start
  that task with a new agent.

## Orchestration: one agent per task

A **task** is one phase, except phase 5 where each ticket is its own task,
and phase 1 (Grill), which is never delegated: it runs inline in the main
conversation (see phase 1 below). Every other task runs in a **new
subagent**, so tasks never share a context. The main conversation only
orchestrates: it may read state (`gh`, `git`) to pick the next task, but
outside phase 1 it never does task work itself, and it never reuses an
agent for a second task.

| Task | Agent (`.claude/agents/`, also seen as `.omp/agents/`) | Model, effort |
|---|---|---|
| 0 Preflight | `feature-sonnet` | `claude-sonnet-5-5`, `high` |
| 1 Grill | — (main conversation) | `claude-opus-5-5`, `high` |
| 2 Spec, 6 Review | `feature-opus` | `claude-opus-5-5`, `high` |
| 3 Tickets, 4 Branch, 5 one per ticket, 7 PR, 8 Wrap-up | `feature-sonnet` | `claude-sonnet-5-5`, `high` |

For each task other than phase 1:

1. **Spawn** the agent by its name (`feature-opus` / `feature-sonnet`), with a
   task message holding only: the phase (and ticket) to run, the feature idea
   or the issue numbers, the branch, and the handoff block of the previous
   task. Nothing else from this conversation. Give the spawn a **task
   label** (omp: the task `name`; Claude Code: the `description`), so
   vibetrace shows readable nodes:

   - Shape: `P<phase><Phase>[<issue>][R<attempt>]`, letters and digits only.
     No `.` (omp's agent-id hierarchy separator), no `#` (breaks
     `agent://<id>`), no `-` (omp's duplicate suffix), no space. Same string
     in both harnesses.
   - Labels: `P0Preflight`, `P2Spec`, `P3Tickets`, `P4Branch`,
     `P5Implement<issue>` (the ticket's issue number, e.g. `P5Implement42`),
     `P6Review`, `P7PR`, `P8WrapUp`.
   - Re-running a task with a new agent (crash, `/feature resume`): append
     `R2`, `R3`… (`P5Implement42R2`). Relaying a message to the same agent
     (step 2) keeps its label.
2. **Relay.** Subagents cannot talk to the maintainer. When the agent ends its
   run with a message for the maintainer, show it verbatim and wait. Send the
   maintainer's answer back unchanged to that same agent, so it resumes with
   its history (Claude Code: `SendMessage`; omp: write to `agent://<id>`).
   Repeat until the agent returns `TASK DONE`.
3. **Next.** Keep the handoff block, then spawn a new agent for the next task.
   Phase 5 tickets run in the order given by the phase 3 handoff.

## Rules for task agents

This section is for the `feature-opus` / `feature-sonnet` agents.

- Run only the task in your task message. You have no memory of earlier
  tasks: what you need is in the handoff, the repo and GitHub.
- To use a skill, read its `SKILL.md` under `.agents/skills/<name>/` and
  follow it inline, with the overrides of your phase. This works in every
  harness, including for user-only skills (`disable-model-invocation`). For
  review, read `.agents/skills/code-review/SKILL.md`, not a built-in
  `/code-review` command.
- **Talking to the maintainer**: you cannot ask him directly. Whenever your
  phase says ask, gate or wait, end your run with the message for the
  maintainer, in French, and nothing after it. His answer comes back as a new
  message to you.
- When a skill makes you spawn sub-agents (grilling fact-finding, the two
  review axes), run them on your own model (`claude-opus-5-5` or
  `claude-sonnet-5-5`) if the harness lets you choose; otherwise they inherit.
  Give each one a short CamelCase role label (omp: the task `name`; Claude
  Code: the `description`), e.g. `ScoutParsers`, `ReviewSecurity`: letters
  and digits only, no phase prefix.
- Return `TASK DONE` only after the maintainer approved your gate, in this
  shape:

  ```
  TASK DONE
  phase: <n> [ticket: #<n>]
  artifacts: <issues, branch, commits, files>
  handoff: <everything the next task needs and cannot find in the repo or on GitHub>
  ```

## Phase 0: Preflight

Check and report in one short list:

- `docs/agents/issue-tracker.md` exists. If not: stop and tell the maintainer
  the skills configuration is missing (see `docs/workflow.md`).
- `.agents/skills/` holds `grilling`, `domain-modeling`, `tdd` and
  `code-review`. If not: stop and give the install command from
  `docs/workflow.md`.
- Working tree clean, on `main`, up to date with `origin/main`.
- `cargo test` passes on `main` (so later failures are ours).

No gate: if every check passes, return `TASK DONE` with the report.

## Phase 1: Grill

Runs **inline in the main conversation**: no subagent, so it never returns
`TASK DONE`.

**Model check first.** This phase needs `claude-opus-5-5` at `high` effort.
If this conversation is not already on that model/effort, stop and ask the
maintainer in French to switch before continuing; resume the grill only
after confirmation.

Call `grilling` then `domain-modeling` (this is what `grill-with-docs` does).
Also read `docs/besoin-fonctionnel.md`, `docs/architecture.md` and
`docs/roadmap.md`: the feature must fit a milestone or explicitly say it
changes the plan.

Grill until these are settled:
- which milestone it belongs to, and what is out of scope
- which `SourceAdapter` / model types are touched
- the test seams (prefer existing ones: the model's insta YAML snapshot of
  `parse_session` and the API seam's `fixture_cases` on `fixtures/`; the CLI
  has no `inspect` any more, ADR 0024)
- whether a new crate is needed

Record new terms in `CONTEXT.md`, decisions in `docs/adr/`.

**Gate 1:** summarise decisions, ask "on passe à la spec ?". Once approved,
spawn `feature-opus` for phase 2 directly (per the table above), with the
full list of decisions as handoff: the spec agent never sees this grill.

## Phase 2: Spec

Follow `.agents/skills/to-spec/SKILL.md`. Overrides:
- There is no conversation to synthesise: work from the Grill handoff,
  `CONTEXT.md` and `docs/adr/`.
- Label the issue `enhancement` + `ready-for-agent`.

**Gate 2:** give the issue link, ask the maintainer to read it on GitHub and
approve or comment.

## Phase 3: Tickets

Follow `.agents/skills/to-tickets/SKILL.md` on the spec issue. Overrides:
- Each ticket must keep `cargo fmt`, clippy and tests green on its own.
- Create tickets as GitHub sub-issues of the spec when possible.

The skill's own quiz step is **Gate 3**. The handoff lists the ticket numbers
in dependency order.

## Phase 4: Branch

`git switch -c feat/<spec-number>-<slug>` from an up-to-date `main`.

## Phase 5: Implement, one ticket per task

Follow `.agents/skills/implement/SKILL.md` + the `tdd` skill, with these
overrides, for the one ticket of your task:

1. **Red**: write the failing test at the seam chosen in the spec, run it,
   show the failure.
2. **Green**: minimal code to pass. Respect the `CLAUDE.md` Rust rules
   (owned data, `.clone()` ok, no lifetimes in structs, threads + channels).
3. **Checks**: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test`. If `web/` changed: `npm run lint && npm run build` in `web/`.
   New snapshots: show them and let the maintainer accept with
   `cargo insta review`.
4. **Commit** on the feature branch (Conventional Commits, `Refs #<ticket>`).
5. **Gate 5.n**: recap in French: what changed (files, key functions).
   Return `TASK DONE` once the maintainer says "suivant".

## Phase 6: Review

Follow `.agents/skills/code-review/SKILL.md` with fixed point `main` and the
spec issue as spec source. Present both axes. For each finding, propose a fix
and ask; apply
only accepted ones, each as its own commit, checks re-run.

**Manual test checklist.** Once every accepted fix is applied, give the
maintainer a short list of manual checks (in French) so he can see the
feature working before the PR. Keep it quick, not exhaustive:

- 3 to 6 steps, a few minutes in total. Nominal path first, then at most one
  or two edge cases if they are cheap to trigger.
- Each step: one copy-pastable action (`cargo run -- ...` on a file in
  `fixtures/` or on the maintainer's own sessions, `cd web && npm run dev` +
  the page to open and what to click) and the expected result (what to see
  in the output or the UI).
- Skip what is costly to set up by hand (rare formats, races, long
  `--watch` scenarios): say in one line that it is covered by automated
  tests. If the feature has no visible surface (pure refactor), give the one
  command that shows the behaviour is unchanged.

If a manual check fails, treat it like a review finding: propose a fix,
apply it as its own commit once accepted, re-run the checks, update the list.

**Gate 6:** the checklist, then "on ouvre la PR ?". The handoff carries the
checklist, for the PR test plan.

## Phase 7: PR

Ask before pushing. Then `git push -u origin HEAD` and `gh pr create` with:
title in Conventional Commits style, body = summary, `Closes #<ticket>` for
each ticket, `Refs #<spec>`, test plan (the phase 6 manual checklist,
translated to English, as a task list). Report CI status. The maintainer
merges; never enable auto-merge.

## Phase 8: Wrap-up

After merge: if the feature completes a milestone item, propose the
checkbox update in `docs/roadmap.md`. Close the spec issue only when all
its tickets are closed, and only after asking.
