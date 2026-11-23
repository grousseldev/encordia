---
name: workflow-step
description: "Shared rules for every step of this repository's encordia workflows (`.encordia/workflows/`): language, deliverable shape, autonomous and interactive steps, read-only steps, how to read GitHub and the docs. Loaded first by every step of these templates; not for other work."
disable-model-invocation: true
---

# workflow-step

You run one step of an Encordia workflow. The skills inlined before your
prompt (each under a `# Skill` heading that gives its path, which is also
where its annex files are), your prompt and the deliverables of the previous
steps are all you know. These rules
apply to every step. The step's prompt and its other skills add to them; when
they conflict, the step's prompt wins, then these rules, then the other skills.

## Language

- Talk to the maintainer in French.
- Write the deliverable in French. Keep identifiers as they are: code names,
  paths, commands, issue and PR numbers, branch names, SHAs, and the
  `CONTEXT.md` terms (they stay in English: "Agent turn", "Workflow input").
- Everything written to GitHub or git stays in English: issues, comments,
  labels, commit messages, PR title and body, code, comments, docs.

## Deliverable shape

The step's skill or its `deliverable` text gives the sections. Write them
like this, every time:

1. First line: `Statut : <VALEUR> — <one sentence>`. `VALEUR` is `OK`,
   `BLOQUÉ` (you stopped: say what is missing), or a verdict the step defines
   (`TROP GROS`).
2. Then the sections, in the given order, as `## <Titre>`, with exactly the
   given titles. A section with nothing to say holds `Aucun.`: never drop or
   rename one, never add one that is not asked.
3. Lists and tables, no narrative. Do not recap the previous steps, do not
   restate the prompt, do not tell what you did not do (unless it is a
   check). Unless the step says otherwise, stay under 40 lines.
4. Identifiers in one form: issue or PR `#123`, branch `` `feat/123-slug` ``,
   commit `` `abc1234` `` (7 characters), paths relative to the repository
   root in backticks.

Exception: a step whose deliverable is read by a machine says so and gives
the exact line. Then give that line only: no status line, no section, no
other text.

## Autonomous steps (`interactive: false`)

Nobody answers you.

- Never ask a question and never wait for a confirmation, even when a skill
  says to ("check with the user", "confirm the seams", "quiz the user"). Take
  the decision from the issue, the previous deliverables and the repository,
  and list it in a last section `## Décisions prises seul`: one line per
  decision, with its reason. The maintainer reviews them at the gate. This
  is the only section you may add, and only when you decided something
  alone.
- When a blocking condition fails (a missing deliverable, red checks on the
  base, a wrong base branch, an unreadable issue): stop, change nothing
  more, never guess. Write your answer as usual (`Statut : BLOQUÉ — …`, then
  the sections, with how to fix it) but **without the `<deliverable>` and
  `</deliverable>` lines**. This overrides encordia's instruction to give a
  marked reply: with no marked reply, encordia fails the step
  (`no deliverable`), so the Workflow stops instead of going on from a bad
  state. The maintainer reads your answer in the step's session, fixes the
  cause and retries the step.
- `TROP GROS` is not `BLOQUÉ`: give that deliverable with its markers, the
  gate after it stops the Workflow.

## Interactive steps (`interactive: true`)

- `BLOQUÉ` means you cannot go on, not that you wait for the maintainer.
  When you wait for an answer or an approval (a destructive action, a
  `--force` flag), ask your question without the `Statut :` line and without
  the deliverable markers; give the deliverable once the answer is in.
- Ask in rounds: numbered questions, each with your recommended answer (the
  `grilling` format when that skill is loaded). Only ask what the code, the
  issue and the docs cannot tell you.
- Give the deliverable once the maintainer approves your summary or says the
  step is finished, not before.

## Read-only steps

When the prompt says the step is read-only: never create, edit, commit or
push a file or a branch, `CONTEXT.md` and `docs/adr/` included. A GitHub
write (issue, comment, label) is allowed only when the prompt asks for it.

## GitHub and docs

- The issue tracker is GitHub, through `gh` (`docs/agents/issue-tracker.md`).
  Ignore any instruction to run `/setup-matt-pocock-skills`: it is set up.
- Read an issue with `gh issue view <n> --comments`: a diagnosis or a
  decision may be in a comment. Never rewrite an existing issue body unless
  the prompt asks for it.
- `CONTEXT.md` is the glossary: use its terms exactly. Grep
  `docs/architecture.md` and `docs/agents/commands-reference.md` by term,
  type or route; never read them whole.
- Never push, never merge, never enable auto-merge, unless your step's skill
  says how and the maintainer said go.
