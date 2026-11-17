# Auditing a vibetrace template

A method to check that a template is as efficient as it can be, in two ways: the quality of its initial prompts, and the factorisation of what several steps repeat. Tokens are the common currency: every decision below is weighed by what it saves or costs in tokens, without losing the quality of the result.

This is a read-only analysis followed by proposals. Never edit the template during the audit: report, let the user pick, then apply the picked changes with the normal procedure of `SKILL.md` (steps 5 to 7). The format rules stay in [REFERENCE.md](REFERENCE.md), which you have already read.

## Principles

1. **The cheapest token is the one never sent.** In order of preference: a static script (0 tokens), a smaller model or a lower effort, a shorter context, then a better prompt.
2. **An agent is for judgement.** If a script gives the same output from the same input, an agent should not produce it.
3. **Every session starts from nothing.** Its fixed cost is `prompt + skill lines and the skills it reads + received deliverables`, paid once per session, and a `for_each` step pays it once per item. Reduce the fixed cost first, then the number of sessions.
4. **Say it once, where it is read on demand.** Text repeated in several prompts is paid several times and drifts.
5. **Never trade correctness for tokens.** A saving that makes an agent guess is a loss. Keep gates and deliverables that protect expensive downstream work.

## Method

Do the steps in order. Show the user the inventory (A) and the ranked findings (E), not every intermediate note.

### A. Inventory (measure before judging)

Build one row per step. Read the template once; do not open other files except to verify a skill or script a finding depends on.

| Step | Source / model / effort | Interactive, gate | Sessions (1, or the number of items of `for_each`) | Prompt size | Skills | Received deliverables (`deliverables_from`) | Own `deliverable` size |
|---|---|---|---|---|---|---|---|

- Size in characters, divided by 4 for a token estimate (`wc -c` on an extracted block is enough). Say "about" and do not pretend to precision.
- For a skill, count its `SKILL.md` size (`wc -c`): it is read in full by each session that lists it.
- For a `for_each` step, ask the author the usual number of items (3? 20?). It multiplies the fixed cost.
- Mark the **hot spots**: the rows with the highest `sessions x (prompt + skills + received deliverables)`, and every step on `high`, `xhigh` or `max` effort or on the most expensive model. Spend the audit there.

### B. Prompt quality (per step)

Score each step against this list. Report only failures, with the quoted line.

**Briefing**
- [ ] Self-contained: says the goal, what to read first (by path, grep target or section, not "the whole docs"), and what is out of scope.
- [ ] Reads by reference, never by pasting: a path or a command, not a copy of a file, a log or a diff. A pasted block is paid again at every session.
- [ ] Tells the agent to **search narrowly**: grep for a symbol or a heading, read a range, instead of reading a huge file (name the huge files if the repository has any).
- [ ] An autonomous step says what to do when a check fails (stop and say why in the deliverable), so it neither guesses nor loops.
- [ ] Says what it must not do when it matters (commit, push, widen the scope), matched by `permissions`.
- [ ] One job per step. A prompt with "then also ... and finally ..." for unrelated jobs hides a missing step or a missing skill.

**Economy of words**
- [ ] No text vibetrace adds by itself (the six items of "What vibetrace adds to the prompt by itself"): marked-reply format, `## Deliverables of previous steps`, `## Input`, the `items` block format, the worktree rules, "read this skill".
- [ ] No restating of a rule the model already follows, no motivational filler, no example the agent does not need. Keep an example only when the format is easy to get wrong.
- [ ] No instruction that duplicates a loaded skill's `SKILL.md` (restate nothing: name the skill).
- [ ] No instruction that duplicates the repository's always-loaded files (`CLAUDE.md`, `AGENTS.md`): the session already has them.
- [ ] Positive, concrete and testable instructions ("run `cargo test` and report the failing test names") rather than vague ones ("make sure it works").

**Inputs and hand-over**
- [ ] Each `{{id}}` is placed where it reads naturally, once. An input that the prompt only needs as a pointer is passed as an id or a path, not a paragraph.
- [ ] The `deliverable` lists only what the next steps need (identifiers, paths, a verdict, decisions), as content, not as a report. Every step that receives it pays for it.
- [ ] Each step lists in `deliverables_from` only the ancestors whose deliverable it really uses. The default (all direct `needs`) is often too much; `[]` is right for a step that works from the repository alone.
- [ ] A long deliverable (a spec, a plan) is stored where the next steps can read it on demand (an issue, a file path) and the deliverable carries its identifier plus a 2 or 3 line summary, when the next steps do not all need the whole text.

**Model and effort**
- [ ] The tier matches the job. Judgement, design and review justify `high` or above; mechanical edits, formatting, triage and summaries rarely need more than `low` or `medium` on a smaller model.
- [ ] No `xhigh` or `max` without a reason the author can state.
- [ ] Do not invent a model name to cut cost: propose a tier and take the exact name from the repository's other templates, or ask.

### C. Factorisation (what several steps repeat)

Look across the prompts, deliverables and skills lists. Ask the author for other templates of the repository that share a step, and compare only the matching steps.

1. **Find repetition.** Search for the same sentence, rule, command or checklist in two or more prompts (a quick `grep -n` of a distinctive phrase is enough). Also look for the same preamble ("Read CONTEXT.md and the ADRs, then..."), the same ending ("run the checks, commit with this convention"), and the same fact re-discovered by several steps (the branch name, the test command, the issue number).
2. **Choose where it goes.** Use the first row that fits.

| The repeated thing is | Move it to | Why |
|---|---|---|
| A fact one step finds and later steps use (branch, issue number, command) | The first step's `deliverable`, then `deliverables_from` | Found once, not re-derived |
| A value the user gives, used by several steps | A top-level `inputs` entry, `{{id}}` where needed | Asked once; each step takes it by id |
| A procedure or convention (>= 5 lines) used by 2+ steps or templates | A skill, listed in `skills` | One line per prompt instead of the text; read on demand; one place to fix |
| A deterministic procedure (see D) | A script in the repository | 0 tokens instead of a reasoning pass |
| Reference knowledge of the repository (vocabulary, rules) | A doc the prompt points at by path or grep target | Read only by the sessions that need it |
| Two consecutive steps with the same context and the same model tier | One step | One fixed cost instead of two (see E) |

3. **Do not over-factor.**
   - A skill used by a single step, or a few lines, costs more (one line in the prompt plus a read of `SKILL.md`) than the text it replaces: keep it inline.
   - A skill listed on a step that does not use it is pure cost: remove it.
   - A skill that grows to mix several jobs is read in full by every session: split it, or move the rarely used part into a file the skill reads only when needed.
   - Factoring into a skill adds an Arming text for triggers: say so when a trigger launches the template.
   - Never move into a skill what is the specific point of a step: the step prompt must still say what this step does.
4. **Check the shared skills.** If the repository already has a shared step skill, the repeated text probably belongs there; list `.agents/skills/` and `.claude/skills/` and reuse before creating.

### D. Scripting what needs no agent

For every step, and every paragraph of a prompt, ask: **could a script give the same output from the same input, with no judgement?** Candidates:

- Querying state: `git` status, branch or diff stats, `gh` listing of issues, PRs, checks or comments, file existence, versions, counting.
- Running tools and **condensing their output**: tests, lint, build, type check, where the agent only needs "pass, or the names of the failures and their first lines".
- Mechanical transformations: renaming, formatting, regenerating files from a source of truth, applying a fixed edit to a list of files, bumping versions, updating generated bindings.
- Creating or checking the starting state: creating a branch with a fixed name, checking a clean tree, checking a required tool is installed.
- Validating a deliverable or an artifact against a fixed rule (an id format, a required section present, a schema).
- Fetching and trimming data: extracting only the needed fields of a JSON, the relevant lines of a log, the part of an issue between two headings.
- Anything the prompt describes as "list all X", "for each Y run Z", "collect", "compare A and B" where the rule is mechanical.

For each candidate, choose the cheapest option that applies:

| Option | When | Saving |
|---|---|---|
| **A repository script, called from the prompt** (`Run scripts/x.sh and use its output.`) | The operation is deterministic but sits inside a step that also needs judgement | The agent stops reasoning, retrying and reading raw output; the script prints a compact result |
| **A script bundled in a skill** (`.agents/skills/<name>/scripts/`) | Several steps or templates need it | One copy; the skill says when to run it |
| **Fold it into a neighbouring step** | The deterministic part was a whole step of its own | One session less, so one fixed cost less |
| **A smaller model at low effort for the step** | It cannot be scripted but is routine | Same session, cheaper tier |
| **A `command` Trigger** instead of an `agent` check, or a `command` pre-filter | The unattended detection is deterministic (see the `vibetrace-trigger` skill) | A check costs no tokens |

Rules for a script that an agent will call:
- Non-interactive, no prompt on stdin, deterministic, idempotent when it can be (running it twice is safe).
- **Output is for a model: short and structured.** Print a verdict plus only what is needed to act (failing test names, the first error lines, counts), never the full log. Put chatter on stderr only if the agent does not need it. Exit non-zero on failure, with one line saying why.
- No secret and no absolute path in it: the repository is versioned. Take what varies from arguments.
- Say in the prompt what to do with a failure of the script (stop and report, or fix and rerun), and give the exact command line.
- Mind `permissions`: a step that runs a script runs a command. Do not raise it to `all` for this alone when the Source's own allowlist can cover the script; if `all` is the only way, say so and weigh it.
- vibetrace has no step that runs a script without an agent: a step is always an agent session. So the real saving is to shrink or remove the session around the script, never to pretend the step runs for free. If a whole step is a script, fold the call into the neighbouring step, or keep it as the cheapest possible step (small model, `low` effort, a prompt of one line that runs the script and hands over its verdict).
- Writing the script is a task of its own. Propose it with its input, its output and where it lives, and write it with the user only after a go. Never invent an existing script: check that it exists.

### E. Structure of the graph

- **Merge** consecutive steps that need the same context, run on the same tier and have no gate between them: the second pays again for reading what the first just read. Typical case: a "read and analyse" step followed by a "write" step on the same files.
- **Split** only for a reason a merge cannot give: a gate, an interactive part, a different model tier (a costly judgement step then a cheap mechanical one), parallelism, or a context so large that one session would not hold it.
- **`for_each`**: worth it when items are independent and each is sizeable. For many tiny items, one step doing them in a loop (with a script) beats N sessions that each re-pay the fixed cost. Keep the common `prompt` short: it is repeated per item, and the item's own `prompt` carries only what is specific. Check that `parallel` items do not edit the same lines (a merge conflict costs a session).
- **Parallel steps**: steps with no `needs` between them run at the same time: faster, not cheaper. Do not add a `needs` that only exists to order output.
- **Gates**: keep one before an expensive or irreversible step (spec, plan, verdict, push); drop one that guards nothing (a gate on a step nobody reads costs the user's time and holds the workflow).
- **Interactive**: only when a conversation really adds value. An interactive step that always follows the same script of questions is a candidate for `inputs` plus an autonomous step.
- **Skills on interactive steps** are read at the start of a long session: keep them tight.

### F. Report

Report in the user's language. Give:

1. **Verdict** in two lines: the main waste, and the estimated order of magnitude of the saving (for example, "about 40% of the fixed context of `implement`, repeated over about 8 items").
2. **The inventory table** of A, shortened to the hot spots.
3. **Findings, ranked by saving per effort.** One row each: `#`, step(s), axis (prompt quality, factorisation, script, structure, model), what is wrong (quote the line), the proposed fix, the estimated saving (tokens per run, or "per item x N"), the risk to quality (none, low, medium) and whether it changes the outputs seen by other steps.
4. **What you verified and what you did not**: skills and scripts you checked exist, a model tier you could not verify, any item count you assumed.
5. **The options**: apply all low-risk findings, pick findings by number, or stop. Wait for the answer. Then apply the picks following `SKILL.md`, run `template check`, and summarise what changed and what stays the same for a manual launch and for the Triggers that launch this template (they go back to "needs review").

Do not report style nits that save no tokens and no quality. Do not list more than about ten findings: group the minor ones in one line.

## Anti-patterns to flag on sight

- A step prompt that re-explains the repository (architecture, glossary) instead of pointing at the file.
- The same "do these 8 things before you commit" list in every implementation step.
- A step whose only job is to run a command and paste its output into a deliverable.
- A reviewer step that receives every deliverable of the chain when it needs the spec and the diff.
- `max` effort on a step that applies a fixed recipe.
- A `for_each` over a list of 30 one-line edits.
- A skill named on every step "just in case".
- A deliverable written as a report ("Summary of what I did...") when the next step needs two identifiers.
- A prompt that tells the agent to "be thorough" and "double check everything" with no stated check.
