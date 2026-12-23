# encordia workflow template: reference

A **template** describes a **workflow**: the steps of an agent workflow, each with its Source (the agent program that runs it), model, effort, skills, prompt and deliverable, and the steps it needs. It is a YAML file, versioned in the repository, at `.encordia/workflows/<name>.yaml`.

This file is the complete format, written for AI models first. It is checked by `encordia template check`, which prints every error with its line: the checker is the final judge, this file is how to get it right the first time. Runtime behaviour (statuses, gates in the UI, merges, the parallel queue, conflicts) is out of scope here: see the encordia README, section Workflows (https://github.com/grousseldev/encordia#workflows).

## Rules

MUST:

- Put the file directly in `.encordia/workflows/`, named `<name>.yaml` (`.yml` files and subdirectories are ignored). The name uses `a-z`, `0-9` and `-`, and does not start with `-`.
- Start with `version: 1`. Give `steps`, a non-empty list.
- Give every step `id`, `source`, `model`, `effort`, `interactive` and `prompt`. Nothing else is required.
- Use `true` and `false` for booleans. `yes`, `no`, `on` and `off` are strings and are refused.
- Quote a number you want as text: `id: "12"`. YAML reads an unquoted `12` or `0x10` as a number, and a number is refused where text is expected.
- List only skills that exist in the repository (`.agents/skills/<name>/SKILL.md` or `.claude/skills/<name>/SKILL.md`).
- Say in `deliverable` what a step hands to the steps after it.
- Run `encordia template check` until it says `ok` (with `--project <dir>` from outside the repository).

NEVER:

- Write `gate: true` on an `interactive: true` step.
- Write `parallel` on a step without `for_each`, whatever its value.
- Point `for_each` at a step that has a `for_each` itself.
- Declare which steps run at the same time. Parallelism comes from `needs` alone: steps that do not need each other run together.
- Repeat in a `prompt` what encordia adds by itself (see "What encordia adds to the prompt by itself").
- Write `permissions: edits` or a `#` in `model` on an `opencode` step, or `permissions: all` on an interactive `opencode` step.
- Use `permissions: all` out of habit: it lets the step run any command with nobody to approve it.
- Invent a model name. Nothing checks that a model exists: a wrong name only fails when the step runs.
- Write a `{{name}}` that is neither `{{input}}` nor the id of a declared input: `check` refuses it, and it would never be substituted.

## Keys

4 top-level keys, then 15 step keys. "Required" means the template is invalid without it.

| Key | Type | Required | Default | Accepted values | Constraints |
|---|---|---|---|---|---|
| `version` | integer | yes | none | `1` | Any other value is the only error reported. |
| `description` | string | no | none | any text | One line is enough. |
| `start_from` | string | no | none | any text; `{{id}}` markers of `inputs` only | The Start ref: the ref a Workflow worktree is created at. An unknown marker is an error on the line of the key; a marker counts as a use of its input. A Workflow of the template always runs in a Workflow worktree created at the Start ref (the Run box and the Arming dialog offer no directory choice); a `<remote>/<branch>` ref is fetched first, and a failed fetch or an unknown ref refuses the launch (`409`). Such a worktree is removed at `done` and `cancelled` when nothing can be lost (Worktree cleanup), so the template needs no `checkout` or clean-up step. |
| `inputs` | list of inputs | no | `[]` | entries with `id` and `question` | Each `id` unique among the inputs and never `input`; each `question` a non-empty string. |
| `steps` | list of steps | yes | none | at least one step | Order is the order shown, not an execution order. |
| `id` | string | yes | none | `a-z`, `0-9`, `-` | Not starting with `-`, unique in the template. |
| `source` | string | yes | none | `claude-code`, `omp`, `opencode`, `copilot` | Which agent program runs the step. |
| `model` | string | yes | none | free text | Not empty. Never checked against a list. `opencode`: `provider/model`, no `#`. |
| `effort` | string | yes | none | `low`, `medium`, `high`, `xhigh`, `max` | Required even for `opencode`. |
| `interactive` | boolean | yes | none | `true`, `false` | `true`: the user works with the agent in a Terminal. |
| `input` | string | no | none | any non-empty text | Deprecated, use top-level `inputs`. The question asked when the workflow is launched. |
| `prompt` | string | yes | none | any non-empty text | `{{input}}` only with `input`. |
| `skills` | list of strings | no | `[]` | names of existing skills | No empty or duplicate entry. |
| `needs` | list of strings | no | `[]` | ids of other steps | No duplicate, no unknown id, no cycle. |
| `gate` | boolean | no | `false` | `true`, `false` | `true` is forbidden when `interactive` is `true`. |
| `for_each` | string | no | none | the id of a step | That step must not have a `for_each`. Implies a need on it. |
| `parallel` | boolean | no | `false` | `true`, `false` | Only on a step with `for_each`. |
| `deliverable` | string | no | none | any non-empty text | Describes what the step hands over. |
| `deliverable_format` | string | no | none | a valid regular expression | Checked against the whole deliverable when it is read: an autonomous step fails (no retry), "Step done" answers 409 and the step keeps waiting. `^` anchors on the start (`^Statut : OK` checks the first line). |
| `permissions` | string | no | `default` | `default`, `edits`, `all` | `opencode`: `default` or `all`; interactive `opencode`: `default` only. |
| `deliverables_from` | list of strings | no | the direct `needs` | ids of ancestor steps | `[]` means none. No duplicate; each must be an ancestor. |

Any other key, at the top level or in a step, is an error: a typo is never ignored.

## Top-level keys

### `version`

The integer `1`. A template with another version reports that one error and nothing else, so write it first.

### `description`

Optional string, shown in the UI. It tells what the workflow is for and when to use another one.

### `inputs`

Optional list of the **Workflow inputs** the template asks for when the workflow is launched, `[]` by default (and `inputs: []` is valid). The Run box asks each question once, in this order, before any step's `input`; every text is required and non-blank, and is frozen with the workflow. Each entry is a mapping with exactly these two keys, both required:

- `id`: `a-z`, `0-9` and `-`, not starting with `-`, unique among the inputs. Input ids and step ids are separate namespaces: an input and a step may share an id. The id `input` is reserved (it keeps meaning the step `input`) and is an error.
- `question`: a non-empty string, shown as the label of the field.

An entry that is not a mapping, an unknown key, a missing key, a malformed, duplicate or reserved `id`, and a blank or non-string `question` are each an error on their line, and so is an `inputs` that is not a list. encordia never interprets a text: `branch` is text handed to the agents, never a checkout.

Each `{{id}}` in the `prompt` of a step is replaced by the text given for that input, as often as it appears (inner spaces and tabs are accepted: `{{ id }}`). Only a `prompt` is substituted, never a `deliverable`, an item's `prompt` or a skill, and there is no fallback section: a text that no `prompt` places is never sent. The substitution is one pass: a text that itself holds `{{branch}}` or `{{input}}` is inserted as written.

A placeholder is `{{`, optional spaces or tabs, a name that follows the id syntax (`a-z`, `0-9` and `-`, not starting with `-`), optional spaces or tabs, `}}`, case-sensitive, on one line. Anything else between braces (`{{ x y }}`, `{{Branch}}`, JSON, quoted mustache) is plain text. `encordia template check` refuses, in a new template:

- a placeholder in a step's `prompt` that is neither `input` nor the id of a declared input, as an error on the `prompt` line (`"prompt" uses {{brnach}}, which names no input`): a typo never reaches an agent;
- a declared input that no step's `prompt` uses, as an error on its entry's line (`input "branch" is used by no step prompt`), so the user is never asked a question whose answer goes nowhere. A placeholder in a `deliverable` is neither checked nor a use.

These two rules apply to `check` only, never to a template frozen with an archived Workflow, which may hold a literal `{{foo}}` and stays readable, retried and resumed.

### `steps`

A non-empty list of mappings. Each mapping is a step, described below.

## Step keys

### `id`

The step's name, used by `needs`, `for_each` and `deliverables_from`. It uses `a-z`, `0-9` and `-`, does not start with `-`, and appears once in the template. Quote a numeric id (`"12"`).

### `source`

`claude-code`, `omp`, `opencode` or `copilot`, written like the CLI's `--source`. The Source decides which program runs the step (`claude`, `omp`, `opencode` or `copilot`) and how `model`, `effort` and `permissions` are passed. A workflow can mix Sources.

### `model`

A non-empty string, passed to the Source as written. It is never checked: if the name is wrong, the step fails when it runs.

With `source: copilot`, `model` is free text (`auto` lets Copilot CLI pick its own model).

With `source: opencode`, `model` is `provider/model` (a non-empty provider, a `/`, a non-empty model that may hold more `/`) and holds no `#` anywhere. The variant comes from `effort`.

### `effort`

One of `low`, `medium`, `high`, `xhigh`, `max`. Required on every step, `opencode` included. It is passed as `--effort` (`claude-code`), `--thinking` (`omp`) or as the model variant (`opencode`).

### `interactive`

`true` or `false`, required. An autonomous step (`false`) runs alone on its prompt and ends when its Source's process exits. An interactive step (`true`) opens a Terminal with the Source's own interface on the prompt, and ends when the user says "Step done". Use `true` for work that needs a conversation (a grill, a diagnosis), `false` for the rest.

- An interactive step has no `gate`: ending it approves it. `gate: true` on it is an error on the `gate` line. (`gate: false` is accepted, and useless.)
- With `source: opencode`, an interactive step takes `permissions: default` only.

### `input`

**Deprecated**: declare the question in the top-level `inputs` list instead and write its `{{id}}` in the `prompt`. `encordia template check` prints a `warning:` line, with its line number, for each step that still has an `input`, and the template page shows the same warnings. A warning never makes the template invalid: the step keeps working as described here, and a launch, a Retry and a Resume are unchanged.

A non-empty string: the question asked to the user when the workflow is launched. The answer is frozen with the workflow. Allowed on any step; a repeated step shares its text between its items.

- `{{input}}` in the step's own `prompt` is replaced by the answer. The placeholder is `{{`, optional spaces or tabs, `input`, optional spaces or tabs, `}}`, case-sensitive, on one line.
- A `prompt` that has no `{{input}}` gets the answer in an `## Input` section instead.
- `{{input}}` in the `prompt` of a step **without** `input` is an error on the `prompt` line, so a placeholder is never sent unfilled.
- Any other `{{name}}` that is not an id (`{{Input}}`, `{{ x y }}`, `{input}`) is plain text and is sent as written. A `{{name}}` that follows the id syntax and is neither `input` nor a declared input is an error (see `inputs`). Nothing else is ever substituted: not a deliverable, not an item.
- A blank, non-string or mapping `input` is an error.

### `prompt`

The step's initial prompt: a non-empty string, usually a block scalar (`prompt: |`). See "Writing `prompt` and `deliverable`" for what to put in it.

### `skills`

A list of skill names. Each must exist as `.agents/skills/<name>/SKILL.md` or `.claude/skills/<name>/SKILL.md` in the repository (`.agents/skills/` is looked at first). No empty or duplicate entry. For each skill, encordia adds one line to the prompt naming the skill's `SKILL.md`: do not write "read the skill" yourself.

### `needs`

The ids of the steps that must be `done` before this one starts. Every id must be another step of the template, listed once, and the steps must form no cycle.

Parallelism is never declared: steps that do not need each other (directly or through other steps) run at the same time. To run two steps one after the other, make one need the other.

### `gate`

`true` makes the user approve the step's deliverable before the steps that need it start (a refusal resumes the step's session with the user's comment). `false` by default.

- Forbidden on an `interactive` step: ending an interactive step approves it.
- On a repeated step, one gate per item.
- Use it where a wrong deliverable would be expensive downstream: a spec, a plan, a review verdict.

### `for_each`

The id of a step whose deliverable lists **items**; this step then runs once per item, one session each. The deliverable of the listed step holds one fenced `items` block, a YAML list of `id`, optional `needs` (other items of the block) and `prompt` (no other key: an item cannot choose its model or permissions).

- `for_each: x` implies `needs: [x]`. Listing `x` in `needs` too is valid, and useless.
- `x` must be a step that runs once: naming a step that has a `for_each` itself is an error. Add a step that needs it and lists the items.
- Items run one at a time, in the order their `needs` allow, in the workflow's directory, unless the step is `parallel`.
- Write in the listing step's `deliverable` what an item is (one per ticket, say). Do not describe the `items` block format: encordia adds it.
- The steps after a repeated step receive every item's deliverable, in run order.

### `parallel`

A boolean, allowed only on a step with `for_each`. On any other step, whatever its value, it is an error on the `parallel` line, and so is a value that is not a boolean.

With `parallel: true`, the items run at the same time, each in its own git worktree and branch, and encordia merges each branch when its item is done (see "Valid but refused at launch" for what it needs). The number of items running at once is capped by `serve --max-parallel-items`, not by the template. Parallel items must not need to edit the same lines: a merge that conflicts is handled by encordia, but costs a session.

### `deliverable`

A non-empty string describing what the step must hand over to the steps after it: its content, not its format. See "Writing `prompt` and `deliverable`".

### `deliverable_format`

Optional. A regular expression (Rust `regex` syntax) that the whole deliverable must match, to guarantee a shape a later step or a Trigger relies on. `template check` rejects one that does not compile. `^` anchors on the start, so `'^Statut : (OK|BLOQUÉ) — '` checks the first line; `^…$` checks the whole text (`$` is the end of the text unless you write `(?m)`).

- Quote it in single quotes (`'^#[0-9]+ https://\S+$'`) so YAML keeps the backslashes.
- An autonomous step whose deliverable does not match fails, with the regular expression and the start of the deliverable as its reason; the deliverable stays visible on the failed step and no step receives it. There is no automatic retry: the user retries or takes over.
- "Step done" on an interactive step is refused with the same message and the step keeps waiting: the user asks the agent for a matching deliverable.
- A repeated step (`for_each`) has one Deliverable format, checked on each item's deliverable.
- Use it only where a wrong shape breaks something downstream; describe the content in `deliverable`, not the regular expression.

### `permissions`

What the step's session may do without asking, when nobody is there to answer. Come from the repository, so they are reviewed like code.

| Value | `claude-code` | `omp` | `opencode` | `copilot` |
|---|---|---|---|---|
| `default` | no flag: the Source's own settings apply | no flag | no flag | no flag (an autonomous step can neither write nor run a shell command) |
| `edits` | `--permission-mode acceptEdits` | `--approval-mode write` (still refuses `bash`: a step that runs commands needs `all`) | **error** | `--allow-tool=write` (writes files, no shell command) |
| `all` | `--permission-mode bypassPermissions` | `--approval-mode yolo` | allowed on an autonomous step only | `--allow-all` |

Warning: `all` runs **any** command, with no confirmation, in the workflow's directory. Give it only to a step that needs to run commands (tests, `git`, `gh`) and whose prompt you trust. Give `edits` or `default` to a step that only reads or writes files.

With `source: opencode`: `permissions` is `default` or `all`. An interactive `opencode` step takes `default` only (an error otherwise, `edits` included). With `source: copilot`, the three values are accepted, autonomous or interactive.

### `deliverables_from`

The steps whose deliverables the prompt receives.

- Absent: the direct `needs` of the step (a `for_each` step counts the step it repeats over).
- `[]`: none.
- A list: exactly those. Each entry must be an **ancestor** of the step (a step it depends on, directly or through other `needs`), exist, and appear once.

So a late step, a review say, can also get the spec from the start of the chain, without needing it directly. A repeated step never receives the other items' deliverables.

## Ids and names

- Step ids and template names use `a-z`, `0-9` and `-`, and do not start with `-`. A template's name is its file name without `.yaml`.
- A numeric-looking id or text must be quoted: `id: "12"`.
- Templates are `*.yaml` files directly in `.encordia/workflows/`.

## What encordia adds to the prompt by itself

encordia builds the final prompt of each session from yours. Do not repeat any of these six in `prompt`, `deliverable` or an item's `prompt`:

1. **The marked-reply instruction**, in every prompt, after your text: "Give this session's deliverable in one reply, between a line `<deliverable>` and a line `</deliverable>`; the last reply holding one is handed to the steps that come next." (an interactive step's adds "when the user ends this step"), followed by your `deliverable` text. The deliverable is the content between those two lines of the last reply that holds them; there is no fallback on the last reply. So `deliverable` describes the content only.
2. **`## Deliverables of previous steps`**, with one `### <step id>` block per step of `deliverables_from` (for a repeated step, one `#### <item id>` block per item inside it). Do not paste or re-ask for them.
3. **`## Input`**, with the user's answer, when the step has an `input` and its `prompt` has no `{{input}}`. It comes before `## Deliverables of previous steps`.
4. **The `items` block instruction**, for a step that another step repeats over (`for_each`): the format of the `items` block, its keys, the id rule and an example, and "The items block goes inside the deliverable."
5. **`## Item <id>`**, last, for each session of a repeated step: the item's own `prompt`, verbatim. The step's `prompt` is the common part.
6. **The worktree instruction**, just before `## Item <id>`, for an item of a `parallel` step: the item works in its own git worktree, on its own branch, must commit all its work, must not switch branches and must not push; encordia merges the branch.

Besides, each skill in `skills` gets one line naming its `SKILL.md` (see `skills`). A Workflow input adds no section of its own: it exists only where you write its `{{id}}` in a `prompt`.

## Writing `prompt` and `deliverable`

`prompt`:

- Write it as a self-contained brief: the session starts with nothing but this prompt, the skills and the previous deliverables. Say what to do, which files or docs to read first, and what is out of scope.
- An autonomous step cannot ask a question: give it everything, and tell it what to do when a check fails (stop and say why, rather than guess).
- State what the step must **not** do when it matters (do not commit, do not push, change nothing in the repository). Pair that with `permissions`.
- An interactive step is a conversation: say what to settle with the user and when it is finished.
- Do not tell the step how to format its reply: the marked-reply instruction does it.
- Put the user's `input` where it reads naturally with `{{input}}`; otherwise leave it to the `## Input` section.
- For a step that lists items, say what an item is and how big (one per ticket, one per file), and which items must come first.
- Refer to other steps' work through their deliverables (`deliverables_from`), not through their id in prose alone.

`deliverable`:

- It is the only thing the next steps see of this step. List what they need to continue: decisions, identifiers (issue number, branch name), file paths, a verdict.
- Describe content, not format: "The spec issue number and its link", "One line per check with its result, and the failing checks with their fix".
- Keep it short: every step that lists this one in `deliverables_from` receives all of it.
- Omit `deliverable` only when nothing needs to be handed on.
- For a step that other steps repeat over, say what the items are (their granularity and ordering), never the block's syntax.

## Full example

A fictional workflow. It uses every key, and the four Sources. Every key line says whether it is required, or optional and its default.

```yaml
version: 1                                   # required
description: Fix a batch of lint warnings, one item per warning   # optional, default none
start_from: "origin/{{linter}}"              # optional, default none; the Start ref, markers of `inputs` only
inputs:                                      # optional, default []
  - id: linter                               # required
    question: The linter whose warnings to fix   # required
steps:                                       # required
  - id: plan                                 # required
    source: claude-code                      # required
    model: claude-opus-5-5                   # required
    effort: high                             # required
    interactive: true                        # required
    skills: [grilling]                       # optional, default []
    input: The lint warnings to fix          # deprecated, prefer `inputs`; optional, default none
    prompt: |                                # required
      Agree with the user on which of these warnings to fix: {{input}}
      Only the warnings of {{linter}} count.
      Read the lint configuration first. Group the warnings so that two groups
      never touch the same lines.
    deliverable: |                           # optional, default none
      One item per group of warnings, with the files it touches, and the
      groups that must go first.

  - id: fix                                  # required
    source: opencode                         # required
    model: anthropic/claude-sonnet-5-5       # required
    effort: medium                           # required
    interactive: false                       # required
    for_each: plan                           # optional, default none
    parallel: true                           # optional, default false
    skills: [tdd]                            # optional, default []
    permissions: all                         # optional, default default
    prompt: |                                # required
      Fix the warnings of this group. Run the linter and the tests before you
      commit, and fix nothing else.
    deliverable: One line per warning fixed, with the commit.   # optional, default none
    deliverable_format: '^- '                # optional, default none

  - id: review                               # required
    source: omp                              # required
    model: claude-opus-5-5                   # required
    effort: high                             # required
    interactive: false                       # required
    needs: [fix]                             # optional, default []
    deliverables_from: [plan, fix]           # optional, default the direct needs
    gate: true                               # optional, default false
    permissions: edits                       # optional, default default
    prompt: |                                # required
      Review the merged changes against the agreed plan. Fix small problems in
      place; do not widen the scope.
    deliverable: A verdict, approve or changes needed, and why.   # optional, default none

  - id: summary                              # required
    source: copilot                          # required
    model: auto                              # required
    effort: low                              # required
    interactive: false                       # required
    needs: [review]                          # optional, default []
    prompt: |                                # required
      Summarise the review in three lines.
    deliverable: The summary.                # optional, default none
```

## Real templates

This repository's own templates are working examples (the links work from a copy of this file):

- [`feature-spec.yaml`](https://github.com/grousseldev/encordia/blob/main/.encordia/workflows/feature-spec.yaml): from a feature idea to a spec issue (a preflight, an interactive grill, a gated spec).
- [`feature-impl.yaml`](https://github.com/grousseldev/encordia/blob/main/.encordia/workflows/feature-impl.yaml): from a spec issue to a PR, with a repeated, parallel `implement` step.
- [`bugfix.yaml`](https://github.com/grousseldev/encordia/blob/main/.encordia/workflows/bugfix.yaml): from a bug report to a PR, with a mandatory regression test, on `opencode`.

## Valid but refused at launch

`encordia template check` only validates the file and the repository's skills. These cases pass it and are refused with a `422` when the workflow is launched (or retried, or resumed), before anything changes:

- **A skill the project's repository does not have.** The launch looks the skills up in `.agents/skills/` and `.claude/skills/` of the project, as `check` does, but `check` may have run against another repository (`--project`) or before the skill was removed. The session reads the skill by its path relative to the workflow's directory, so a workflow run in another worktree needs it there too; nothing checks this.
- **A Source `serve` does not index.** `serve --source <one>` indexes that Source only. A template with a step on another Source is refused, naming the Source and its steps. Without `--source`, every Source is indexed.
- **A `parallel` step with no `git`.** `git` must be on the `PATH` of the shell that started `serve`.
- **A `parallel` step in a project with no git repository.**
- **A `parallel` step in a directory that is not a git working tree** (the workflow's directory, or a bare repository). encordia never falls back to running the items one at a time.

Nothing checks that a model exists, that a model name suits its Source, or that an `effort` suits a model: a wrong name fails when the step runs, not at launch. A Source's program (`claude`, `omp`, `opencode`) missing from `serve`'s `PATH` is not checked at launch either: the step fails when it runs, with `program … not found on PATH`.

## Launched by a Trigger

A **Trigger** (`.encordia/triggers/<name>.yaml`) launches a Workflow of one template of the same repository when its condition is met, on a machine where the user armed it. The template does not change and carries no trigger key. A template that a Trigger launches must obey these rules, which `encordia template check` reports on the trigger file, not on the template:

- **Declare Workflow inputs, not a Step input.** A Trigger can only give Workflow inputs: it must give every id of `inputs` as a text and no other id. A template with a Step `input` is refused as a trigger target, so move the question to `inputs` and write its `{{id}}` in the prompt. A template with no inputs takes `inputs: {}` or no `inputs` key in the trigger.
- **Gates and interactive steps are allowed.** The Workflow then waits for the user at that step, as one launched from the Run box does. While it waits it is `waiting`, and the Trigger launches no other Workflow for the same Subject.
- **Write the inputs for a machine.** A trigger gives each input a fixed text or one with markers (`{{key}}`, `{{subject}}`, and the values of its kind such as `{{scheduled-at}}` or `{{deliverable-<step>}}`). Nobody answers a question, so each input should be a value (a branch, an issue number), not an instruction to ask for more.
- **Name the steps whose deliverable another Workflow reads.** A `workflow_end` trigger reads `{{deliverable-<step>}}` of the watched template, so the step's `deliverable` should say exactly what it holds (an issue number, not a sentence). A step with no deliverable gives an empty text, and a blank input is refused at launch.
- **Any edit asks for a new review.** The trigger file, the launched template and the directory of every skill of its steps (`SKILL.md`, scripts and reference files: every text file) are part of the Arming: after a `git pull` that touches one, the trigger is "needs review" until it is armed again from a diff.

The file format of a trigger, with an example for the `cron` kind, one for the `workflow_end` kind and one for a structured `command` (one Workflow per Subject, a Baseline check at arming) and one for an `agent` (a paid session at each check, whose `source`, `model`, `effort`, `permissions` and `skills` follow the rules of a step), is in the [Triggers section of the guide](https://github.com/grousseldev/encordia/blob/main/docs/guide.md#triggers). `encordia template check` validates triggers too, and `encordia template check <file>` treats a file with a top-level `when` key as a trigger.

## Common errors

| Message (shortened) | Fix |
|---|---|
| `unknown key "skils", expected …` | A typo: use the key from the table. |
| `missing required key "interactive"` | Add it: `true` or `false`. |
| `an interactive step has no "gate"` | Remove `gate: true`, or make the step autonomous. |
| `"parallel" is only allowed on a step with "for_each"` | Add `for_each`, or remove `parallel`. |
| `"for_each" names "b", which is itself repeated` | Add a step that needs `b` and lists the items; repeat over that one. |
| `"prompt" uses {{input}} but the step has no "input"` | Add `input: <question>`, or remove the placeholder. |
| `"prompt" uses {{brnach}}, which names no input` | A typo, or an input to declare: fix the name, add an entry to `inputs`, or reword the text so it holds no `{{id}}`-shaped word. |
| `input "branch" is used by no step prompt` | Write `{{branch}}` in the `prompt` of a step that needs it, or remove the entry from `inputs`. A placeholder in a `deliverable` does not count. |
| `"deliverables_from" names "x", which is not a step this step depends on` | Add `x` to `needs` (or to a step it needs), or remove it. |
| `"deliverables_from" lists "x" twice` / `"needs" lists "x" twice` | Remove the duplicate. |
| `"needs" names "x", which is not a step` | Fix the id: it is another step of the same template. |
| `dependency cycle: a -> b -> a` | Break the cycle: a step cannot (indirectly) need itself. |
| `malformed id "Fix_1"` | Use `a-z`, `0-9` and `-`, not starting with `-`. |
| `must be a string, found the number 12 (quote it to use it as text)` | Quote it: `"12"`. |
| `unknown source "claude"` | Use `claude-code`, `omp`, `opencode` or `copilot`. |
| `"model" must be "provider/model" for an OpenCode step` | Write `anthropic/claude-sonnet-5-5`. |
| `"model" must not contain "#" for an OpenCode step` | Remove `#…`: the variant comes from `effort`. |
| `OpenCode has no "edits" permissions, use default or all` | Use `default` or `all`. |
| `an interactive OpenCode step only takes permissions "default"` | Remove `permissions`, or make the step autonomous. |
| `skill "x" not found in .agents/skills/ or .claude/skills/` | Create the skill, or fix its name. |
| `unsupported version` | Write `version: 1`. |
| `invalid YAML: …` | Fix the syntax at the line given (indentation, an unquoted `: ` or ` #` in text). |

## Final checklist

- [ ] The file is `.encordia/workflows/<name>.yaml`, `<name>` follows the id rule.
- [ ] `version: 1`, and every step has `id`, `source`, `model`, `effort`, `interactive` and `prompt`.
- [ ] Every id is unique and uses `a-z`, `0-9`, `-`; numbers are quoted.
- [ ] No `gate: true` on an interactive step; `parallel` only with `for_each`; `for_each` names a step that runs once.
- [ ] `opencode` steps: `model` is `provider/model` with no `#`; `permissions` is `default` or `all` (`default` when interactive).
- [ ] `permissions: all` only where commands must run unattended.
- [ ] `{{input}}` only in a step that has `input`; every other `{{name}}` is the id of a declared input, and every declared input is used by some step's `prompt`.
- [ ] `deliverables_from` names ancestors only; each step whose deliverable a later step needs has a `deliverable` that says what it is.
- [ ] No prompt repeats what encordia adds by itself.
- [ ] Every skill listed exists in the repository.
- [ ] `encordia template check` says `ok` for the file. Run it again after every fix until it does.
