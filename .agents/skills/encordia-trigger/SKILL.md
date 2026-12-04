---
name: encordia-trigger
description: "Guide a user from "I want this to start by itself" to an Encordia Trigger (`.encordia/triggers/*.yaml`), and adapt their existing workflow templates to it (inputs, prompts, gates). Use when the user wants encordia to launch a workflow on its own (at a cron time, after another workflow ends, when a command fails, when an agent finds something), or to create, change, check or audit a trigger (cost of its checks, of the workflows it launches, scriptable operations)."
---

# encordia-trigger

Turns "I want this to happen by itself" into an Encordia **Trigger**: a YAML file at `.encordia/triggers/<name>.yaml` that launches a Workflow of **one existing Template** of the same repository. The complete format is in [REFERENCE.md](REFERENCE.md), next to this file. Writing or changing the template itself is the job of the `encordia-template` skill (`../encordia-template/`, next to this skill).

A trigger is the easy half. The hard half is that a template written for a human at the Run box is often wrong for a machine: it asks questions nobody answers, waits on gates, or assumes a conversation. So this skill always compares the need with the existing workflows before it writes anything.

Use the glossary terms exactly (the Glossary of `REFERENCE.md`): **Trigger**, **Trigger kind**, **Arming**, **Trigger check**, **Occurrence**, **Occurrence key**, **Subject**, **Firing**, **Baseline check**. Never say hook, schedule, automation, rule, watcher, event, poll, or enable/activate for Arming. Talk to the user in their language; the files stay in English.

## Procedure

1. **Read `REFERENCE.md`** in full before proposing or writing anything.

2. **Understand the need, briefly.** Settle these four points, asking only what the request leaves open (one short message, proposals rather than open questions):
   - **What must happen**: which work should start by itself, and what a good result is.
   - **When**: a time of day or week, the end of another workflow, a failing or changing state a script can read, or something only judgement can spot.
   - **How often it may fire, and for what**: one launch per night, per PR, per spec? This is the **Subject**.
   - **Who is in the loop afterwards**: is it acceptable that the Workflow waits for the user at a gate or an interactive step?
   If the idea is still vague after that, load the `grilling` skill and stress-test it before going on.

3. **Inventory what exists.** Before choosing anything:
   - List `.encordia/workflows/*.yaml` and `.encordia/triggers/*.yaml`, and read the templates that could serve the need. Do not read all of them in depth: names and `description` first, then the 1 or 2 candidates in full.
   - List `.agents/skills/` and `.claude/skills/` (an agent trigger and the template steps can only name skills that exist).
   - Note the Source, model and effort the existing templates use: they are the defaults to propose.
   - Check that the new trigger would not form a `workflow_end` cycle with an existing one (the checker refuses it, better to see it now).

4. **Pick the Trigger kind** with the decision guide in `REFERENCE.md` ("Choosing a kind"). The rule of thumb: the cheapest kind that can tell. `cron` and `workflow_end` cost nothing to check; `command` is a free script; `agent` is a paid session at every check, so use it only when a script cannot decide (drafts, labels, ambiguity). Say why you picked it, and say the cost when it is `agent`. If the user asks for `agent` and a script would do, propose the `command` and let them choose.

5. **Fit the template to the trigger.** This is the core of the skill. For the template that would be launched, run the **fit analysis** of `REFERENCE.md` ("Fitting a template to a trigger") and show the user a short table, one row per gap: what is wrong, why it matters for a machine launch, the proposed fix. Then offer the three options and let the user pick:
   - **Reuse as is** when there is no blocking gap.
   - **Adapt the template** (minimal edit: add or rename an input, move a Step `input` to `inputs`, tighten a prompt, give a step a `deliverable`) when the template is only launched this way or the edit keeps manual launches working. State every effect on manual launches from the Run box: a new input adds a question there.
   - **Create a dedicated template** (often a copy trimmed of its interactive steps, named after the trigger's purpose) when the manual and automatic uses diverge. Prefer this over bending a template that people launch by hand.
   Apply template edits by following the `encordia-template` skill (including its question about Source, model and effort for any new step). Never edit a template silently: say what changes and wait for the go. A template edit makes every trigger that launches it "needs review", so list those triggers.

6. **Design the Occurrences** (for `command` and `agent`; `cron` and `workflow_end` have them built in). Settle, and explain in one line each:
   - the **key**: stable for the same thing, new when the thing needs work again (`pr-42@<head sha>`, not a timestamp, not a bare PR number);
   - the **Subject**: what must never run twice at once (usually the PR or issue);
   - the **values** the template inputs need, one per input id that is not a fixed text.
   Then map each template input to a fixed text or a `{{marker}}` of the kind.

7. **Ask for the agent's `source`, `model` and `effort`** when the kind is `agent`, in one message with a proposal and its origin (the existing templates), the way `encordia-template` does. Remind the rules: `source` is `claude-code`, `omp`, `opencode` or `copilot` (free `model`, any `permissions`); with `opencode`, `model` is `provider/model` with no `#` and `permissions` is `default` or `all`; `effort` is `low` to `max`. For a detection task, propose the cheapest model that can do it (the reference trigger uses a small model at `low` effort). The agent check is autonomous and read-only in intent: write `Change nothing` in its prompt, and give `permissions: all` only if it must run commands such as `gh`, saying so.

8. **Write `.encordia/triggers/<name>.yaml`**, with a `<name>` that says what is launched and when (`nightly-deps`, `spec-to-impl`), `a-z`, `0-9` and `-`. Follow the reference: exactly one kind under `when`, every template input given and no other, only markers the kind provides, no repetition of what encordia adds to an agent prompt. Do not put a directory in the file: it is chosen at Arming.

9. **Run `encordia template check`** (`--project <dir>` from outside the repository, or `template check <file>` for the trigger alone; if `encordia` is not on the PATH, ask the user how to run it) and fix until the trigger and every template you touched say `ok`. The checker lists all errors at once: fix them all before running it again.

10. **Sum up** in this order, short:
    - what launches what, and when (kind, `every`/cron, key, Subject);
    - the template changes made and their effect on manual launches;
    - what the check cannot see: a model name nothing verified, a `command` script that must exist and be executable, a cron time in the local time of the machine that runs `serve`, the cost of an `agent` check;
    - **what the user must do**: the skill never arms anything. Arming is done on the project page, section Triggers, by reading the diff, choosing the directory (a Workflow worktree from the Default branch by default) and, for a structured `command` or an `agent`, whether to consume the current Occurrences (Baseline check; paid for an agent) or launch for them. Until then the trigger does nothing, and any later edit of the trigger, its template, its skills' `SKILL.md` or its script puts it back in "needs review".
    Never push or commit unless asked.

## Audit

When the user asks to audit, optimise or reduce the cost of a trigger, or when a trigger runs often and costs more than expected, follow [AUDIT.md](AUDIT.md) (after `REFERENCE.md`). It covers the trigger (cheapest kind, check cost per day, key and Subject, inputs passed as identifiers) and then the launched template, with the method of `../encordia-template/AUDIT.md`, weighed by firings per week. It is read-only: report ranked findings with their estimated token savings, wait for the user's pick, then apply with the procedure above.

While designing a new trigger (steps 4 to 8), apply its principles without running the audit: the cheapest kind that can tell, a short deterministic `agent` prompt, a key that changes only when the thing does, ids rather than content in the inputs, and a `command` script instead of an `agent` check wherever a script can decide.

## Rules of conduct

- Start from the user's workflows, not from a blank file. A trigger that launches a template nobody reads is an anti-pattern.
- Ask few questions, propose defaults, and always say where a value comes from (an existing template, the reference).
- Never invent a model name, a script, a skill or a marker. If a `command` needs a script that does not exist, write it with the user (and say it becomes an Arming text) or fall back to another kind.
- Be explicit about unattended risk: a workflow launched by a trigger runs while nobody watches. `permissions: all` on its steps, a missing gate before a push or a PR, and an `agent` check running every minute are the three things to question out loud.
- When only reviewing a trigger, skip steps 2, 4 and 7, and report findings against the reference checklist. An efficiency audit is a separate request: see "Audit".
