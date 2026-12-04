---
name: encordia-template
description: "Create, edit, review or audit an Encordia workflow template (`.encordia/workflows/*.yaml`). Use when the user asks for a workflow template, an Encordia workflow, to change or check one, or to audit it for prompt quality, repeated text across steps, scriptable operations and token cost."
---

# encordia-template

Writes or reviews an Encordia workflow template, a YAML file at `.encordia/workflows/<name>.yaml` in the target repository. The complete format is in [REFERENCE.md](REFERENCE.md), next to this file.

## Procedure

1. **Read `REFERENCE.md`** in full, before writing anything: the rules, the key table, what encordia adds to the prompt by itself, and the cases that are valid but refused at launch.
2. **Ask a few questions at most** if the need is vague: what the workflow is for, its steps in order, which ones need the user (interactive) or their approval (gate), which ones repeat over a list. Skip this when the request is clear, and propose defaults rather than asking about every key.
3. **List the target repository's skills** (`.agents/skills/` and `.claude/skills/`): a step can only name skills that exist there. Reuse them in `skills` where they fit.
4. **Ask the user for the `source`, `model` and `effort` of each step**, once the steps are known and before writing the file. Ask about all the steps in one message: a table with one row per step (its id, what it does, whether it is interactive) and a proposed `source`, `model` and `effort` for each, which the user confirms or changes. Base the proposals on the models the repository's existing templates use, and say where each value comes from. Remind the user of the rules that apply: `source` is `claude-code`, `omp`, `opencode` or `copilot`; with `opencode`, `model` is `provider/model` with no `#`, and an interactive step takes `permissions: default` only; `effort` is `low`, `medium`, `high`, `xhigh` or `max`. Wait for the answer, even when the request seems clear. When editing an existing template, ask only about the steps you add or whose Source changes. When only reviewing a template, skip this step.
5. **Write `.encordia/workflows/<name>.yaml`** (or edit the existing file), following the reference: no forbidden combination, no repetition of what encordia adds by itself, and a `deliverable` on every step whose deliverable a later step needs.
   When a step of the template you edit has an `input`, replace it with an entry of the top-level `inputs` list (`id`, `question`) and put the explicit `{{id}}` in the step's `prompt`: the Step `input` is deprecated, `template check` warns about it, and the `## Input` section it adds when the prompt has no `{{input}}` does not exist for `inputs`. A new template never uses a step `input`.
6. **Run `encordia template check`** (`--project <dir>` from outside the target repository; if `encordia` is not on the PATH, ask the user how to run it) and fix the file until it says `ok`. Do not stop on the first error: it lists them all.
7. **Sum up** the step graph (which steps run in what order, which run at the same time) and what each step hands over to the next ones, and point out anything the check cannot see: `permissions: all`, a model name nothing verified, and the launch-time refusals of the reference.

## Audit

When the user asks to audit, optimise, shorten or reduce the cost of a template, or to check that its prompts are good or that steps repeat themselves, follow [AUDIT.md](AUDIT.md) (after `REFERENCE.md`): inventory, prompt quality, factorisation, scripting what needs no agent, graph structure, then a ranked report with estimated token savings. It is read-only: wait for the user's pick before editing, then apply with the procedure above.

Also apply its principles while writing a new template (steps 5 to 6): short self-contained prompts, short deliverables, a minimal `deliverables_from`, no repeated text, and a script for anything deterministic. Offer the full audit once the new template is written when it has 4 or more steps, a `for_each`, or a repeated block of text. Do not run it unasked on a small template.
