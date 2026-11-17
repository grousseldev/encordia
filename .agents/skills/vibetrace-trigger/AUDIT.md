# Auditing a vibetrace trigger

A method to check that a Trigger, and the template it launches, spend as few tokens as possible for the same result. It has two parts: the Trigger itself (the cost of knowing when to fire), then the launched template, which is audited with the method of `.agents/skills/vibetrace-template/AUDIT.md` (read it now, do not copy it here).

Same rules as there: read-only analysis, ranked findings with an estimated saving, the user picks, then you apply the picks with the normal procedure of `SKILL.md` and the `vibetrace-template` skill. Never edit during the audit. Never invent a script, a model name or a skill: check it exists.

## Why a trigger changes the arithmetic

A trigger runs again and again, unattended. A waste that is small in one manual run is paid at every Firing, and an `agent` check is paid even when nothing fires. Count in **tokens per day or per week**, not per run:

`cost = checks x (cost of one check) + firings x (cost of one Workflow)`

Estimate `checks` from `every` (`5m` is 288 a day), `firings` from how often the thing really happens (ask the user, or read the trigger's page: Firings and "trigger check" sessions). Say the assumption.

## Part 1: the Trigger

### 1. Kind: is it the cheapest that can tell?

Walk the decision order of `REFERENCE.md` ("Choosing a kind") again, with the cost in mind:

| Found | Finding | Fix |
|---|---|---|
| `agent` whose prompt runs a fixed command and applies a fixed rule (a `gh pr list --json` and a filter) | A script decides: the agent only runs it and reformats it, a paid session per check for nothing | Replace by a structured `command` that prints the JSON lines |
| `agent` where a script can do the **selection** and only the **judgement** is fuzzy (is this comment a request for change?) | The agent also does the mechanical filtering, over a larger input | A `command` cannot feed an agent, so shrink the agent's search: exact `gh` command with `--json` fields and `--limit`, filters in the command line, not in prose. Or let a `command` over-select and move the judgement into the first step of the launched Workflow, which then pays only when something exists |
| `cron` or `command` that fires and whose first step finds there is nothing to do | A full Workflow session spent to learn "nothing" | Make a `command` (structured, with a Subject) fire only when work exists |
| `agent` check with `every: 1m` to `5m` | Hundreds of paid sessions a day | Lengthen `every`, go manual only (leave `every` out and use Check now), or move to `command` |
| `command` that polls often a slow or rate-limited API | Free in tokens, but flaky and slow | Lengthen `every`, set `timeout`; not a token matter, mention only |

### 2. The check itself (`command` and `agent`)

- **`command` stdout is small**: only the JSON lines, nothing else. Unread output is free, but a script that prints a lot into `{{stdout}}` of an edge trigger sends it into the template inputs: trim it in the script.
- **`agent` prompt** (paid at every check, so every word counts):
  - It states only what to look for, how to decide, what not to touch, how to build the key, the Subject and the values. It never describes the `occurrences` block, the deliverable instruction or the skills' paths: vibetrace adds them.
  - It names the exact commands and fields (`gh pr list --state open --json number,headRefOid,isDraft --limit 50`), so the session does not explore. Everything that is a mechanical rule is written as a rule, not left to be found.
  - It does not ask the agent to deduplicate: vibetrace never sends the keys already consumed. Remove any "skip what was already handled".
  - It ends with "Change nothing".
  - It lists no skill it does not need. A skill on a check is read at every check and is an Arming text.
- **Model and effort** are the cheapest that can tell: a detection task normally runs on the smallest model at `low` effort. A `medium` or above on a check needs a reason.
- **`permissions: all`** only when a command like `gh` must run; say it.
- **Baseline check and manual only**: a Baseline check is a paid session at Arming for an agent. If handling the current Occurrences is acceptable, launching for them avoids it; say the choice at Arming. A trigger the user fires by hand a few times a week is best manual only (no `every`: 0 checks a day).

### 3. Key and Subject (waste hides here)

- A **key** that changes without the thing changing (a timestamp) fires a Workflow every check: the worst possible waste. A key that never changes fires once, ever.
- **No Subject** on something that can arrive in a burst launches several Workflows at once; a Subject serialises them and one launch consumes all the pending keys of the Subject. Pick the Subject so that one Workflow handles the whole pending state.
- A `workflow_end` on `status: [done, failed]` when the follower is useless after a failure launches a Workflow for nothing: narrow `status`.

### 4. Inputs given to the template

- Pass **identifiers**, not content: a PR number, a branch, an issue number, not the PR body or a log. The launched session reads what it needs itself and the inputs are copied into prompts (and into every session that has the `{{id}}`).
- A `{{stdout}}` of an edge trigger into an input: trim it in the script, or pass only the field the template needs.
- `{{deliverable-<step>}}` of the watched step: it should hold one value (an issue number). A long deliverable is copied into the input, so the watched template's step must keep it short (see the template audit).
- Values of a structured `command` or an `agent` are short strings.

## Part 2: the launched template

Run the audit of `.agents/skills/vibetrace-template/AUDIT.md` on it (inventory, prompt quality, factorisation, scripting, graph), with these changes of emphasis for an unattended launch:

- **Weigh each finding by the firings per week**, not per run: a saving of 3 000 tokens in a step that fires 100 times a week outranks a 30 000-token saving in one that never fires.
- **Scripting weighs more.** A trigger usually repeats the same deterministic start: check out the PR, create the branch, collect the failing test names, list the comments to handle. If the Subject or the inputs already give the identifier, a script that builds the starting state removes a reasoning pass from every Workflow. The trigger's own `command` can often print the data (a title, a base) as `values`, so the template does not re-fetch it: check that no template step runs the same `gh` query as the check did, and pass it as an input instead.
- **No wasted sessions to find out there is nothing to do.** The check should already have established there is work. A first step that only re-verifies what the check proved is cost to remove (keep a cheap guard if the state can change between the check and the launch, and say why).
- **Idempotence in the prompt costs tokens and saves more**: "if the branch or PR already exists, use it" is worth its line.
- **A dedicated template** (see the fit analysis) is also the place to cut cost: drop interactive steps, gates that nobody will see, and skills only a human flow needs. Compare the saving with the cost of maintaining two templates, and say it.
- Remember the effects: a template edit puts every trigger that launches it in "needs review", and the same goes for the edit of a script named in `run`, a skill's `SKILL.md`, and the trigger file.

## Report

Use the report format of the template audit (verdict, inventory of hot spots, ranked findings, what was verified, options), with these additions:

- Start with the **cost line**: `checks/day x check cost + firings/week x Workflow cost`, with the assumptions, so the user sees whether the check or the Workflow dominates.
- Tag each finding **Trigger** or **Template**, and say for a Template finding whether it changes manual launches.
- Report **what the user must do at Arming** after the edits (a new diff to read, a Baseline check to consume or launch for).
- If the trigger is already cheap, say so in one line and stop: no list of nits.
