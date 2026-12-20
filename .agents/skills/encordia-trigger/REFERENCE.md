# encordia trigger: reference

A **Trigger** launches a Workflow of one template of the same repository when a condition is met, on a machine where the user armed it. It is a YAML file, versioned in the repository, at `.encordia/triggers/<name>.yaml` (`.yaml` only, directly in that directory, `<name>` in `a-z`, `0-9`, `-`). It launches nothing else than a Workflow: no bare session, no other action.

This file is the format and the design guidance, written for AI models first. `encordia template check` is the judge and prints every error with its line. Full documentation: the Triggers section of the guide (https://github.com/grousseldev/encordia/blob/main/docs/guide.md#triggers). The template format is in `../encordia-template/REFERENCE.md`.

## Glossary

- **Trigger**: a versioned file of a project (`.encordia/triggers/<name>.yaml`) that tells encordia when to launch a Workflow of one Template. It does nothing on a machine until armed there.
- **Trigger kind**: what a Trigger watches: cron, Workflow end, command or agent.
- **Arming**: the user accepting a Trigger on one machine, as its file, its template, the directory of each of its skills (`SKILL.md` and every other text file, scripts included) and its command script are now, with the local choice of the Workflow directory (none when the launched template has a `start_from`: its Workflow worktree is always made at that Start ref). Any later change to those texts puts the trigger back in "needs review".
- **Trigger check**: one evaluation of an armed Trigger's condition (a cron due time, a Workflow end, its command, its agent session). A **Manual check** is one the user asks for ("Check now").
- **Baseline check**: the check made at Arming, which consumes the current Occurrences without launching anything.
- **Occurrence**: one thing a check found that may launch a Workflow: a key, an optional Subject and values.
- **Occurrence key**: the stable identity of an Occurrence. Once consumed, it never launches again.
- **Subject**: what an Occurrence is about (a PR, the ended Workflow). At most one Workflow runs or waits per Subject.
- **Firing**: what encordia decided and recorded for one Occurrence: launched, deferred or refused.

Never say hook, schedule, automation, rule, watcher, event or poll for a Trigger, nor enable or activate for Arming.

## Rules

MUST:

- Start with `version: 1`. Give `when` (exactly one kind) and `template` (a valid template of `.encordia/workflows/` of the same repository).
- Give, under `inputs`, **every** Workflow input id the template declares, each as a text, and no other id. A template with no inputs takes no `inputs` key or `inputs: {}`.
- Quote a number or any text YAML would read as another type: `spec-issue: "42"`. A number under `inputs` is refused.
- Use only markers that the kind provides (tables below).
- Run `encordia template check` until the trigger says `ok`.

NEVER:

- Write two kinds under `when`, or an unknown key anywhere (a typo is never ignored). The top-level keys are `version`, `description`, `when`, `template`, `name`, `inputs`, and no others.
- Target a template that uses the deprecated Step `input`: a trigger can only give Workflow `inputs`. Migrate the template first.
- Put a directory, a branch or a worktree in the file: it is a local choice made at Arming.
- Write a branch in the trigger to make its Workflow start there: put `start_from` in the launched template (`start_from: "origin/{{source}}"`, markers of its `inputs`, fed by the Occurrence `values`). Arming then shows the fixed line "Workflow worktree from `<start_from>`". A launch refused because the fetch fails or the ref is unknown is a `refused` Firing (recorded once per reason) that keeps the Occurrence key, so every Trigger check retries it.
- Write markers in the `prompt` of an agent check or in a template: markers are replaced in `name` and `inputs` values only.
- Close a cycle between `workflow_end` triggers (a template that launches itself included): refused.
- Use a hard-coded secret or path in `run`, `prompt` or `inputs`: the file is versioned.

## Top-level keys

| Key | Required | Contents |
|---|---|---|
| `version` | yes | `1` |
| `description` | no | one line: what it does and when |
| `when` | yes | a mapping with **exactly one** key: `cron`, `workflow_end`, `command` or `agent` |
| `template` | yes | name of a template of the same repository |
| `name` | no | the Workflow's name, with markers. Default `<trigger> <YYYY-MM-DD HH:MM>`. Control characters become spaces, cut at 100 characters, never refused. Two workflows can share a name |
| `inputs` | by template | input id → fixed text, or text with markers |

## Markers

`{{name}}`, `name` in `a-z`, `0-9`, `-`, no dot, replaced in one pass in `name` and `inputs` values (an inserted text is never read again, capped at 64 KiB). Every Occurrence provides `{{key}}` and `{{subject}}` (empty without a Subject). A marker that names no value of the kind is an error.

| Kind | Markers added |
|---|---|
| `cron` | `{{scheduled-at}}` (`YYYY-MM-DD HH:MM`, local time) |
| `workflow_end` | `{{workflow-id}}`, `{{workflow-name}}`, `{{workflow-status}}`, `{{deliverable-<step>}}` for each step of the watched template (empty text when the step has no deliverable or is not `done`; a blank input is refused at launch) |
| `command`, edge mode | `{{stdout}}`, `{{exit-code}}` |
| `command`, structured mode | each id of `values` |
| `agent` | each id of `values` |

`cron` has no `{{key}}`-based Subject; in `cron`, `{{workflow-id}}` is an error.

## Choosing a kind

| The need | Kind | Cost of a check |
|---|---|---|
| At fixed times (nightly, weekdays at 9) | `cron` | none |
| Chain: when workflow A ends, launch B with A's result | `workflow_end` | none |
| A script can tell exactly: tests red, PR behind, file present, API status | `command` | none (the Workflow spends tokens only when it fires) |
| Judgement needed: drafts, labels, ambiguous or fuzzy cases, reading text | `agent` | a paid session at every check, `every` 1 min at least, or none (manual only: a session only when you press Check now) |

Decision order: `cron` or `workflow_end` if they fit; else `command` if a script can say it; `agent` last. For `command`: `edge` when the thing is "a result that changes" (one launch on the transition), `structured` when there are several things to handle independently (one Occurrence each, one Workflow per Subject).

## Kinds

### `cron`

```yaml
when:
  cron: "0 3 * * 1-5"
```

Five fields `minute hour day-of-month month day-of-week`, in the **local time of the machine that runs `serve`**. Numbers (day of week `0` to `7`), `*`, `a-b`, `a,b`, `*/n`, `a-b/n` only: names (`MON`), macros (`@daily`) and `L`, `W`, `#`, `?` are refused. When both day fields are restricted, either matches. Key: the due time (RFC 3339). No Subject. A due time missed while `serve` was off or the Trigger pause was on is lost, never made up. If the previous Workflow still waits at a gate, the due time lapses (it is not queued).

### `workflow_end`

```yaml
when:
  workflow_end:
    template: feature-spec     # same repository only
    status: [done]             # optional; done and failed; default [done]; never cancelled
```

Key and default Subject: the ended Workflow's id (two ended workflows launch two Workflows in parallel). Only Workflows that ended after the Arming count; an end during the Trigger pause or while "needs review" is recorded as missed and never chained. A Workflow that fails, is retried and ends `done` has one key. The watched step's `deliverable` is what `{{deliverable-<step>}}` carries: make it say exactly one thing (an issue number, a branch), not a sentence.

### `command`

```yaml
when:
  command:
    run: [./scripts/check.sh, --quiet]   # argv, never a shell
    every: 5m                            # optional; 1 minute at least. Left out: manual only
    timeout: 2m                          # optional, 1 s to 10 min, default 60 s
    mode: edge                           # optional: edge (default) or structured
    on: failure                          # edge only: failure or success
```

`run` is a non-empty list, one value per item; encordia never runs a shell (write `sh -c` yourself if you want one: it is armed too). The program is looked up on `serve`'s `PATH`, or relative to the project root when it holds a `/`. It runs in the project root with `serve`'s environment, stdin closed, stdout and stderr read up to 64 KiB each. The first check runs at once after Arming, then every `every` since the last start (without `every` the trigger is manual only: the timer never checks it, it has no Next due time and no Baseline check); a check due while the previous runs is skipped. A repository script named in `run` is an **Arming text**: changing it puts the trigger in "needs review". The files that script reads or runs in turn are not covered. A missing program or a timeout is a Trigger check failure (recorded, the trigger stays armed).

- **edge** (`on: failure | success` required): fires once on the transition into that result, or on the first result after Arming if it matches. Key `exit:<n>@<check date>`, no Subject, markers `{{stdout}}`, `{{exit-code}}`. No Baseline check.
- **structured** (`values: [...]` required, `[]` for none, instead of `on`: an `on` is an error): the command prints one JSON line per Occurrence on stdout:
  ```json
  {"key": "7@3f9c2ab", "subject": "7", "values": {"title": "Fix the cache", "base": "main"}}
  ```
  `key` non-empty one-line string, `subject` optional one-line string, `values` an object of strings holding every declared value (an undeclared value is ignored). Blank lines ignored. A non-zero exit is a Trigger check failure and the output is not read; a bad line is a failure while the other lines still count. Value ids use the id rule and are never `key` or `subject`, no repeat. A Baseline check is offered at Arming. The script must **print nothing else** on stdout (logs go to stderr).

### `agent`

```yaml
when:
  agent:
    every: 30m                # optional; 1 minute at least. Left out: manual only
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    permissions: all          # optional, default: default
    skills: []                # optional
    values: [pr, branch, base] # required, possibly empty
    prompt: |
      List the open pull requests ... Change nothing.
```

`source` (`claude-code`, `omp`, `opencode` or `copilot`), `model`, `effort`, `permissions`, `skills` follow the rules of a step (Copilot CLI: free `model`, any Permissions; OpenCode: `provider/model` with no `#`, `permissions` `default` or `all`; skills must exist). The session is always autonomous, in the project root, **outside any Workflow**, with **no `timeout`** (a check runs until its process exits; stopping `serve`, the Trigger pause and disarming kill it). The `SKILL.md` of its skills are Arming texts.

encordia appends to the `prompt` by itself: the path of each skill, the deliverable instruction, the format of the `occurrences` block, the declared `values`. The keys already consumed are never sent to the agent: deduplication is encordia's. So the prompt says only **what to look for, how to decide, what not to touch, and how to build the key, the Subject and the values**. It never describes the block syntax. The agent answers with one fenced `occurrences` block in its deliverable, one JSON line each; an empty block means nothing found. A non-zero exit, no Marked reply, no block, several blocks and a bad line are Trigger check failures (good lines still count).

Write the prompt so it is deterministic and read-only: name the exact commands when they exist (`gh pr list --json ...`), the filter in plain rules, and end with "Change nothing: no checkout, no push, no comment". Each check is billed to the trigger's page ("trigger check" sessions); the Baseline check at Arming is a paid session too.

## Check now and manual only (`command` and `agent`)

Every armed `cron`, `command` or `agent` trigger has a **Check now** button (project page row and trigger page header): a **Manual check**. For `command` and `agent` it runs the same check as a due one (same Occurrences, Firing decision, Subjects and consumed keys) and its start becomes the base of `every`; while a Baseline check is pending it makes that one. For `cron` it makes one Occurrence at once (key `manual:<time>`, `scheduled-at` of the click, no Subject) and the Next due time does not move. It is refused (button greyed with the reason) when the trigger is not armed, needs review, is invalid or removed, during the Trigger pause, or while a check runs. On an `agent` it starts a paid session. The Last check and the Firings say "by hand".

Leave `every` out of a `command` or `agent` and the trigger is **manual only**: only Check now checks it, it has no Next due time, no Baseline check and no "Include current occurrences" box, and its first check handles everything that exists. A present `every` is still validated (a duration, 1 minute at least), so a typo is never read as manual only. Use it for the reference case: a structured `gh` script printing one Occurrence per review comment not handled yet, the PR as Subject, so that one click gives one Workflow per PR. Prefer a manual-only `command` to a manual-only `agent` when a script can tell, and a short `every` only when you want it to run on its own.

## Occurrence design (command structured and agent)

- **Key = identity of the thing at the state that needs work.** `pr-42@<head or base sha>`: a new push or a base that moved is a new key; the same state never fires twice once consumed. A key made of a timestamp fires at every check; a key that never changes fires once, ever. Both are bugs.
- **Subject = what must not run twice at once.** At most one Workflow running or waiting per Subject; a pending Occurrence of that Subject is `deferred` and retried when the blocking Workflow leaves `running` and `waiting`; one launch consumes all the pending keys of the Subject, with the values of the most recent. No Subject means no serialisation: two Occurrences launch two Workflows at once. A `workflow_end` Subject is the ended Workflow itself.
- **Values = exactly what the template inputs need**, as short strings (ids, numbers, branch names, never long text the agent would have to repeat).
- Firings: `launched` (key consumed), `deferred` (key kept), `refused` (key kept, one record per reason: invalid template, Source not indexed, missing skill, Start point refused). `serve --source <one>` refuses a template with a step on another Source.

## Fitting a template to a trigger

For the template the trigger would launch, check each point. A gap is worth reporting even when the file would pass `check`.

| Point | Gap | Fix |
|---|---|---|
| **Step `input`** | A trigger cannot give it; `check` refuses the target. | In the template: move to a top-level `inputs` entry (`id`, `question`) and write `{{id}}` in the step's `prompt`. |
| **Missing input** | The template asks for something the trigger has no source for. | Find a value among the kind's markers. If none, change the template so the agent finds it itself, or drop the input. |
| **Input that is an instruction** (`"Describe what to do"`) | Nobody answers. An input must be a **value** (a branch, an issue number, a scope), fixed or from a marker. | Reword the question and the prompt around a value. |
| **Input the trigger never uses** | Template input without a counterpart is an error. | Provide it, fixed or marked. |
| **Blank deliverable of the watched step** (`workflow_end`) | The input gets an empty text and the launch is refused. | Give the step a `deliverable` that says exactly the value read (e.g. "The spec issue number only"). |
| **Interactive step** | The Workflow waits for a person; it stays `waiting` and blocks its Subject. Valid, but not "automatic". | Keep it if the human is wanted; else make it autonomous in a dedicated template, or end the unattended part before it. |
| **Gate** | Same: the Workflow waits for approval, and for `cron` a due time lapses meanwhile. | Good before a push or PR; make sure someone will see it (Home: Workflows in progress). |
| **Unsafe unattended ending** | A step that pushes, merges or comments with `permissions: all` and no gate runs with nobody there. | Add a `gate: true` before the irreversible step, or narrow `permissions`. |
| **Prompt assumes a conversation** (`ask the user`, `confirm with me`) | An autonomous step cannot ask. | Rewrite as "if X fails, stop and say why in the deliverable". |
| **Prompt assumes a state** (a given branch, a clean tree, the repo root) | The Workflow starts in a Workflow worktree detached from the Default branch. | Say how to create or check out what it needs (`create the branch chore/deps-<date> from HEAD`). `gh pr checkout` fails if the PR branch is already checked out elsewhere. |
| **Idempotence** | The same trigger may launch again for a similar thing. | Make the prompt tolerate existing branches and PRs (check before creating). |
| **Skills** | Each skill in the steps (and in an agent check) is an Arming text; it must exist. | List them with the user: they will be reviewed at Arming. |
| **Shared template** | Edits change the Run box (a new input is a new question) and put every trigger that launches it in "needs review". | Prefer a dedicated template when manual and automatic uses differ. |
| **Cost and model** | A trigger launches work repeatedly. | Check the models and efforts of the steps are intended for repeated runs. |

After the analysis offer: reuse as is, adapt the template (minimal edit), or create a dedicated template (via `encordia-template`).

## Full examples

Each passes `check` in a repository with the templates it launches.

```yaml
# .encordia/triggers/nightly-deps.yaml (cron)
version: 1
description: Update the Rust and npm dependencies every weeknight
when:
  cron: "0 3 * * 1-5"
template: deps-update
name: "deps {{scheduled-at}}"
inputs:
  scope: Cargo.lock and web/package-lock.json, within the declared ranges
```

```yaml
# .encordia/triggers/spec-to-impl.yaml (workflow_end)
version: 1
description: Implement each spec as soon as feature-spec has published it
when:
  workflow_end:
    template: feature-spec
    status: [done]
template: feature-impl
name: "impl — {{workflow-name}}"
inputs:
  spec-issue: "{{deliverable-spec}}"
```

```yaml
# .encordia/triggers/tests-red.yaml (command, edge)
version: 1
description: Start a fix workflow when the checks go red
when:
  command:
    run: [./scripts/check.sh, --quiet]
    every: 5m
    timeout: 2m
    on: failure
template: fix-checks
name: "fix exit {{exit-code}}"
inputs:
  output: "{{stdout}}"
```

```yaml
# .encordia/triggers/rebase-my-prs.yaml (command, structured)
version: 1
description: Rebase my pull requests that are behind their base
when:
  command:
    run: [./scripts/prs-behind.sh]
    every: 15m
    mode: structured
    values: [title, base]
template: rebase-pr
name: "rebase #{{subject}} {{title}}"
inputs:
  pr: "{{subject}}"
  base: "{{base}}"
```

```yaml
# .encordia/triggers/rebase-my-prs-agent.yaml (agent)
version: 1
description: Rebase my open pull requests that are behind or in conflict
when:
  agent:
    every: 30m
    source: opencode
    model: anthropic/claude-haiku-5-5
    effort: low
    permissions: all
    values: [pr, branch, base]
    prompt: |
      List the open pull requests authored by the gh user (gh pr list --author
      @me --state open --json number,headRefName,baseRefName,isDraft,labels,mergeStateStatus).
      Keep those whose mergeStateStatus is BEHIND or DIRTY, that are not drafts
      and have no "do-not-rebase" label. For each one read the sha of its base
      branch on origin (gh api). Change nothing: no checkout, no push, no comment.
      One occurrence per pull request: key "pr-<number>@<base sha, 7 characters>",
      subject "pr-<number>", values pr, branch (headRefName) and base (baseRefName).
template: rebase
name: "rebase PR {{pr}}"
inputs:
  pr: "{{pr}}"
  branch: "{{branch}}"
  base: "{{base}}"
```

## Common errors

| Message (shortened) | Fix |
|---|---|
| `unknown key "…"` | A typo: use the keys of this file. |
| `"when" must have exactly one kind` | Keep one of `cron`, `workflow_end`, `command`, `agent`. |
| `unknown template "x"` / `template is invalid` | Name an existing, valid template of `.encordia/workflows/`; run the check on it. |
| `template uses a Step input` | Migrate it to a top-level `inputs` entry (see the fit table). |
| `missing input "x"` / `unknown input "y"` | `inputs` must give exactly the template's input ids. |
| `inputs.x must be a string` | Quote it: `"42"`. |
| `marker {{x}} names no value` | Use a marker of the kind (marker table), or declare it in `values`. |
| `invalid cron expression` | Five numeric fields, no names, no macros, no `L W # ?`. |
| `deliverable-<step>` names no step | Fix the step id in the watched template. |
| `status` errors | Non-empty list of `done` and `failed`, no repeat, never `cancelled`. |
| `dependency cycle` between triggers | Break the `workflow_end` chain (including a template launching itself). |
| `edge` mode without `on` / `on` on structured / `values` missing | `edge` needs `on: failure|success`; `structured` needs `values:` and no `on`. |
| `every` / `timeout` out of range | `every` ≥ 1 min; `timeout` 1 s to 10 min. |
| `run` empty or not a list of strings | A list, one argument per item, no shell string. |
| agent `source`, `model`, `effort`, `permissions`, `skills` | Same rules as a step: see `encordia-template` REFERENCE. |
| `invalid YAML` | Indentation, or an unquoted `: ` or ` #` in text. |

## Final checklist

- [ ] The file is `.encordia/triggers/<name>.yaml`, `<name>` follows the id rule; `version: 1`.
- [ ] Exactly one kind under `when`, chosen for its cost (`agent` only when a script cannot tell).
- [ ] `template` exists, is valid, has no Step `input`; every input id is given, none is unknown, numbers are quoted.
- [ ] Every marker belongs to the kind's table; `name` reads well after substitution.
- [ ] Inputs are values a machine can supply, not questions.
- [ ] Key changes when the thing needs work again and is stable otherwise; Subject says what must not run twice at once.
- [ ] `command`: script exists and is executable, prints only JSON lines on stdout in structured mode, `on` only in edge mode; `every` and `timeout` in range.
- [ ] `agent`: prompt is read-only, deterministic, states key, Subject and values, and does not repeat the block format; Source, model, effort and permissions confirmed with the user.
- [ ] The launched template has no unsafe unattended ending (a gate before any push or PR) and every skill it names exists.
- [ ] Template changes were agreed, validated (`check`), and their effect on manual launches and on other triggers stated.
- [ ] `encordia template check` says `ok` for the trigger and for every template touched.
- [ ] The user knows the trigger is not armed, and what Arming will show (diff, directory, Baseline check).
