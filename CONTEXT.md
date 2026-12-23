# Encordia

Local tool to observe and drive AI-assisted dev workflows: reads the session
files written by coding agents, shows agents/subagents with tokens, duration and
cost, and launches new sessions on a Source from the browser.

## Language

### Sources and cost

**Source**:
A coding agent whose sessions Encordia reads: Claude Code, oh-my-pi, OpenCode or Copilot CLI.
_Avoid_: provider (that is the model vendor), harness, tool

**LLM call**:
One request to a model and its response. Every LLM call a session made counts, including those later hidden from the agent's context (abandoned branch, compacted history).
_Avoid_: turn, message, API response

**Context size**:
The tokens an LLM call sends to the model as its prompt (input, cache read and cache write). For an agent, the Context size of its last LLM call whose size is not zero. It is never summed across calls or agents.
_Avoid_: context usage, context length, tokens used, fill

**Context window**:
The maximum number of input tokens a model accepts, according to the Price table (`max_input_tokens`). It may be larger than the window a Source configures for a session. The UI label "Context window" shows the Context size against it.
_Avoid_: context limit, max tokens, context length

**Recorded cost**:
The cost of an LLM call as written in the session file by the source itself, when the source computes it.
_Avoid_: real cost, actual cost

**Estimated cost**:
The API-equivalent cost Encordia computes from token usage and the Price history, for each LLM call at the price in force on the call's date and with the call's own model. Never stored: it is computed at read time, so a corrected price version fixes past figures. A sum is estimated as soon as one of its parts is. An LLM call whose model the Price history does not know is not counted as zero: the sum carries its number of unknown calls, shown as `+?` (a call that used no token costs 0 and is never unknown).
_Avoid_: computed cost, API cost

**Price table**:
The LiteLLM table of per-token model prices and context windows, downloaded and kept locally by Encordia; the only source of new prices and of a model's Context window. `serve` records it in the Price history each time it loads one.
_Avoid_: price list, pricing file, catalog (oh-my-pi's own catalog is not a price table)

**Price history**:
The versions of each model's prices and Context window that Encordia has seen, kept in the Archive (one row per model each time its price or window changed in a loaded Price table). It prices an LLM call at the version in force on its date, a call older than every version taking the model's oldest one. It lets the Archive alone price past sessions offline. `serve --prices` uses one version of the current table, valid at every date instead.
_Avoid_: price archive, price log, rate card

**Subscription**:
A user's plan with a model provider (Claude Pro, Team, Enterprise…), whose limits renew over windows of time or a monthly spend. Encordia shows its current state for each Tracked Source, as the account the Source is logged into reports it.
_Avoid_: provider (that is the vendor), Source (that is the tool), quota (that is the limit, not the plan), plan

**Subscription limit**:
One limit of a Subscription, either a Subscription window (5-hour, Weekly, Weekly Opus or Sonnet: a used fraction and a reset time) or a Spend limit (an Enterprise account's monthly spend: an amount used over an amount allowed).
_Avoid_: quota (alone), rate limit (the API's per-key limits), cap

**Subscription measurement**:
The state of a Subscription's limits at one moment, with the account it belongs to, obtained through one Source. It is dated by when the provider measured it and held by `serve` in memory, never archived.
_Avoid_: snapshot, sample, reading

**Tracked Source**:
A Source whose Subscription the user asked Encordia to follow. Off by default.
_Avoid_: declared source, subscribed source

**Measurement channel**:
How a Source gives its Subscription measurement. Cache is the copy the Source keeps on disk (Claude Code). Token is a call to the provider with the Source's own access token, read on each check, never stored or refreshed (OpenCode).
_Avoid_: method, backend, provider

**Cache hit rate**:
The share of the prompt tokens that were read from the prompt cache: cache read over input, cache read and cache write, over the LLM calls whose size is not zero and that are not `<synthetic>`. Shown for a step, an item and an agent; a dash when there is nothing to divide.
_Avoid_: cache ratio, cache efficiency

**Peak context size**:
The largest Context size among an agent's LLM calls (same exclusions as the Cache hit rate); for a step or an item, the largest among its sessions' main agents, and for a repeated step the largest of its items'. Shown in a step's Usage tab next to the context curve and the number of compactions.
_Avoid_: max context

### Sessions and storage

**Session**:
The run of one main agent and its subagents, as a Source records it. Identified by its Source and the id the Source gives it; the same id under two Sources is two sessions.
_Avoid_: conversation, transcript (that is one agent's file)

**Forked copy**:
A message an OpenCode fork copied from the session it was forked from, kept with its original date, so earlier than the fork's own creation. It stays in the fork's Session file but is neither an LLM call nor a Timeline entry, so a fork's cost and Timeline start at the fork and the original's history is not counted twice.
_Avoid_: duplicate, inherited message

**Session store**:
Where a Source keeps its sessions: a directory of Session files (Claude Code, oh-my-pi, Copilot CLI) or a database (OpenCode).
_Avoid_: storage, backend, database (for the concept)

**Session file**:
One file a Source writes for a session: an agent's transcript, or a file that describes a subagent (Claude Code's `.meta.json`); or, for a Source whose Session store is a database, one session's rows read from it, one record per line. Files the Source writes alongside but Encordia does not read (logs, tombstones) are not session files.
_Avoid_: log, trace, virtual file

**Session reference**:
What designates a session in its Session store: the path of its main file, or the id the Source gives it.
_Avoid_: locator, handle, key

**Archive**:
Encordia's local copy of the raw lines of every session file it has read, kept even after the Source deletes the file. It holds the last content read from each session file, not a history of its versions.
_Avoid_: index, cache, database

**Indexing**:
Adding sessions found in the Sources' Session stores to the archive, or updating those whose session files changed.
_Avoid_: import, sync, ingestion

**Watching**:
Indexing again every time a Source writes to its Session store, until the user stops it.
_Avoid_: live mode, tailing, sync

**Session change**:
A session that indexing has just added to the archive or updated in it; what watching reports.
_Avoid_: event, notification (those name the mechanism: file-system events, SSE)

### Projects and launching

**Project**:
The git repository a session ran in, worktrees counted with their main repository, or the session's working directory when it ran outside git. A user can also declare a project before it has any session. Its worktrees are the ones its repository registers, whether or not a session ran in them.
_Avoid_: repo, workspace, folder

**Terminal**:
The interactive terminal, shown in Encordia's interface, in which Encordia runs a Source's own interface for the user. One terminal can produce several sessions (the user may clear the conversation and start another). For OpenCode and Copilot CLI, only the session it was launched or resumed on is followed; a session begun there with `/new` (or `/fork`, `/resume` for Copilot CLI) or opened in another tab is not.
_Avoid_: console, shell, PTY (that is the mechanism)

**Directory command**:
The `cd` command to a directory, its path quoted for a POSIX shell when it needs to be, that Encordia shows and copies so the user can paste it into their own terminal. It never runs anything.
_Avoid_: shortcut, link, open command, terminal command (a Terminal is Encordia's own)

**Launched session**:
A session that ran in one of Encordia's terminals outside a workflow: started there, resumed there, or begun there after the user cleared the conversation. As opposed to a session Encordia only found on disk, or a step's session (linked to its workflow instead, even when it runs in a terminal). A session begun with `/new` in an OpenCode terminal, or with `/new`, `/fork` or `/resume` in a Copilot CLI terminal, is not one.
_Avoid_: spawned session, managed session, resumed session (a resumed session run in a terminal is a launched session)

**Session name**:
The label the user gives a launched session in Encordia when launching or resuming it.
_Avoid_: title (that is the one a Source generates for its sessions)

**Repository status**:
Where the repository stands in one directory of a project (its root or a worktree): the branch or detached HEAD, ahead and behind its upstream and the Default branch, the Uncommitted files, and the git operation in progress. Read from git on demand, never archived.
_Avoid_: git status (that is the command), state, health, sync status

**Project context**:
A project's local base of information, in `.encordia/context/` of its main checkout, written by agents and read by Encordia. It keeps the why of changes, the decisions and the known pitfalls, never fast-changing state.
_Avoid_: context (alone), journal, log, memory, notes

**Context entry**:
A dated file of `entries/` about a change, a decision, an ADR, a release, an incident or a milestone, with its front matter (`date`, `kind`, `refs`, `areas`) and its **Why** and **Watch out** parts.
_Avoid_: journal entry, log entry, note, record

**Default branch**:
The remote's default branch as the repository knows it locally, as of its last fetch: `origin/HEAD`, else `origin/main`, else `origin/master`.
_Avoid_: main (that is a name), trunk, base branch (it would be confused with Diff base)

**Uncommitted file**:
A file no commit has recorded yet, whether staged, modified, untracked or conflicted.
_Avoid_: dirty file, change, pending change

**Worktree removal**:
The user asking Encordia to remove one of a project's worktrees (never its root, never an Item worktree) with `git worktree remove`, from the "Remove worktree" button of the Repository section. The worktree must be used by no running Terminal and no Workflow in progress, and must not be locked; its branch is kept. What would be lost (Uncommitted files, commits no branch keeps) is thrown away only after an explicit confirmation that counts it.
_Avoid_: delete, prune (that is `git worktree prune`), clean up (that is the Worktree cleanup, which Encordia makes on its own), discard for the removal itself (that is the internal undo of a failed launch; "discard" only names throwing away the work that would be lost, as in the Discard checkbox and the `discardable` refusal)

### Workflows

**Template**:
A YAML file versioned in a project's repository, or in a Shared repository an Include names, that describes the steps of a workflow: for each step its Source, model, effort, skills, prompt and deliverable, the steps it needs, whether it is interactive or gated, the input it asks for at launch, if any, the inputs it asks for at launch and, optionally, its Start ref (`start_from`).
_Avoid_: workflow (that is one execution of a template), pipeline, definition

**Workflow**:
One execution of a template, launched by Encordia: the sessions linked together, one or more per step (one per item of a repeated step, a new one when a failed step is run again).
_Avoid_: run, execution, pipeline, job

**Workflow directory**:
The directory a Workflow's steps run in: the project root, one of its worktrees, or its Workflow worktree. The items of a parallel step run in their Item worktree instead.
_Avoid_: cwd, working dir

**Workflow name**:
The label of a workflow, given by the user when launching it, by the Trigger that launched it, or generated from the template name and the launch date and time. Two workflows can share a name.
_Avoid_: title, run name

**Workflow status**:
Where a workflow stands, derived from its step statuses and whether it was cancelled: cancelled (the user cancelled the workflow), running, waiting (a step needs the user), failed (a step failed and nothing else can start), stopped (by the user or because Encordia's server stopped) or done. Cancelled takes precedence over stopped, waiting, running, failed and done.
_Avoid_: state, phase, paused (Encordia never suspends a running session)

**Workflow in progress**:
A Workflow that is `running`, `waiting` or `stopped`; what "In progress (N)" counts.
_Avoid_: active workflow (that is `ActiveWorkflow`, the engine's in-memory structure), open workflow, unfinished workflow (a `failed` one is unfinished too)

**Step status**:
Where one step of a workflow stands: pending, running, waiting (for its gate, or for the user in its terminal), done, failed or stopped. A step whose needed step failed stays pending. For a unit in its Step terminal, `running` also covers "the Agent turn of its Main agent is in progress", and `waiting` for the user means that Agent turn has ended.
_Avoid_: state, phase

**Step**:
One stage of a template, run as its own session with its own Source, model, effort and skills. A step starts once every step it needs is done; steps that do not need each other run in parallel.
_Avoid_: task (that is omp's tool and a `/feature` unit), phase, stage, job

**Effort**:
The reasoning level a template asks for a step (`low`, `medium`, `high`, `xhigh`, `max`), which Encordia passes to the step's Source: `--effort` for Claude Code, `--thinking` for oh-my-pi, the Model variant for OpenCode, `--reasoning-effort` for Copilot CLI.
_Avoid_: thinking level, reasoning effort, variant (that is OpenCode's mechanism)

**Model variant**:
A named configuration of a model that OpenCode applies (`provider/model#variant`) and records on each Reply; "default" when none is asked for.
_Avoid_: effort (that is the template's field), mode

**Deliverable**:
The text a step hands to later steps: what the last marked reply of its session holds between its deliverable tags. By default the steps that need it receive it; a step can instead name the earlier steps whose deliverables it receives. The template tells the step what it must contain, and can give it a Deliverable format.
_Avoid_: output, handoff, artifact, result, last reply, final message

**Deliverable format**:
A regular expression a step's `deliverable_format` states and the whole Deliverable must match, checked when the Deliverable is read, before it is handed on. An autonomous step whose Deliverable does not match fails; "Step done" on a step the user ends is refused and the step keeps waiting. A repeated step has one, checked on each item's Deliverable.
_Avoid_: schema, validation rule, output format

**Marked reply**:
A Reply in which the session gives its deliverable, between a line `<deliverable>` and a line `</deliverable>`.
_Avoid_: deliverable message, tagged message, final answer

**Step input**:
The text the user gives, when launching a workflow, for a step whose template asks for it, as opposed to a Workflow input, shared by every step; frozen with the workflow, it replaces `{{input}}` in the step's prompt, or is added to the prompt in its own section when the prompt has no `{{input}}`. Deprecated: new templates use Workflow inputs.
_Avoid_: parameter, argument, variable, prompt (the prompt is the whole text the step's session receives)

**Workflow input**:
A text the user gives once when launching a workflow, for an input the template declares; frozen with the workflow, it replaces every `{{<id>}}` in the steps' prompts. Required, never interpreted by encordia.
_Avoid_: parameter, variable, argument, template input (the text belongs to the workflow, the template only asks for it), global input

**Inlined skill**:
The text of a skill's `SKILL.md`, without its YAML front matter, copied into the prompt of a step under a heading that gives its path, before the step's own prompt. Read each time the prompt is built.
_Avoid_: embedded skill, skill content, loaded skill

**Interactive step**:
A step whose session the user talks to, in a terminal opened with the step's prompt. The user ends it in Encordia, which is also its approval; quitting the Source does not end it. The other steps are autonomous: they run without the user and end when their Source's process exits.
_Avoid_: manual step

**Gate**:
The user's approval of an autonomous step's deliverable, required before the steps that need it start. Refusing it sends the user's comment back to the same session, which produces a new deliverable. An interactive step has no gate: the user approves it by ending it.
_Avoid_: checkpoint, validation, review

**Takeover**:
The user resuming, in a terminal, the session of an autonomous step that failed or waits for its gate, and finishing the step by hand, as for an interactive step. Ending the step approves it.
_Avoid_: manual mode, fallback

**Step terminal**:
A Terminal that runs the session of a step or an item of a Workflow: an interactive step or item, or a Takeover. Its Diff tab shows the unit's Step diff by default, the Directory diff of its directory one click away. A Terminal of a launched session is not one, nor a Terminal resuming a step's session outside its Workflow.
_Avoid_: workflow terminal, step session

**Permissions**:
What a step's session may do without asking the user, as its template says: the Source's own settings, file edits, or everything.
_Avoid_: approval mode, permission mode (those are the Sources' own settings)

**Item**:
One unit of work a repeated step runs once for, listed by the step it repeats over in its deliverable's items block: an id, the items it needs and a prompt, nothing that changes what the session may do. Each item has its own session, status and deliverable, and its own approval when the step has a gate; the step's status follows its items. Items that do not need each other are independent, like steps: an item whose needed item failed stays pending, the others go on.
_Avoid_: element, entry, iteration, sub-step, ticket (that is one possible kind of item)

**Parallel step**:
A repeated step whose template allows its independent items to run at the same time, each in its own item worktree, within the limit set for Encordia's server. The other repeated steps run their items one at a time in the workflow's directory.
_Avoid_: concurrent step, fan-out, batch

**Item worktree**:
The git worktree, on a branch of its own, that Encordia creates for one item of a parallel step and in which that item's session works. When the item is done, Encordia merges its branch into the workflow's directory (after a Conflict resolution when the merge conflicts), so the items that need it start from its work.
_Avoid_: sandbox, copy, checkout, clone (a Workflow worktree is another thing: it belongs to a workflow and Encordia makes its Worktree cleanup)

**Session worktree**:
The git worktree, on a branch of its own that starts at the Default branch, that Encordia creates when the user asks "New session" to start a session apart from the project's other directories. Encordia neither merges nor removes it on its own once its session runs: the user may ask for its Worktree removal. The one exception is a launch whose Terminal fails to start right after the worktree was made: Encordia then removes that worktree and its branch, so a failed launch leaves nothing.
_Avoid_: sandbox, copy, checkout, clone (an Item worktree is another thing: it belongs to a parallel item and Encordia removes it; a Workflow worktree is another thing too: it has no branch of Encordia's and belongs to a workflow)

**Workflow worktree**:
The git worktree Encordia creates, at launch and on request, for one workflow to run in: detached at its Start point, it becomes the workflow's directory. Encordia never merges it. It removes it on its own only to undo its own creation when the launch fails right after it, and by its Worktree cleanup when the workflow becomes `done` or `cancelled` and nothing can be lost; the user may ask for its Worktree removal otherwise. The Item worktrees of its parallel steps start from it and are merged into it.
_Avoid_: sandbox, copy, checkout, clone, isolated directory (an Item worktree and a Session worktree are other things)

**Start ref**:
The value of a template's `start_from` key, before or after the substitution of the Workflow inputs (only `{{id}}` markers of its inputs): any ref git resolves to a commit (a branch, a remote branch, a tag, a SHA). A Workflow of a template that has one always runs in a Workflow worktree that Encordia creates at it, after fetching it when it is `<remote>/<branch>`; the Run box and the Arming dialog then offer no directory choice.
_Avoid_: branch, checkout, base

**Worktree cleanup**:
Encordia removing a Workflow worktree on its own, without force, when its workflow becomes `done` or `cancelled` and nothing can be lost; otherwise it keeps the worktree and records why. It never deletes a branch and never runs at `failed` or `stopped`. Distinct from Worktree removal, which the user asks for.
_Avoid_: prune, purge, delete

**Start point**:
The ref and commit a Workflow worktree starts from: the Default branch or a Clean branch, chosen in the Run box, or the resolved commit of a Start ref.
_Avoid_: base branch (confused with Diff base and Default branch), source branch, parent branch

**Clean branch**:
A local branch whose upstream exists, that is neither ahead of nor behind that upstream as of the last fetch, and whose checked-out directory, if any, has no Uncommitted file.
_Avoid_: up-to-date branch, synced branch, dirty/clean worktree

**Conflict resolution**:
Encordia resuming in the background the session of an autonomous item of a parallel step whose merge conflicted, with a fixed instruction: merge into its branch the commit the workflow's directory was at when the merge conflicted, resolve the conflicts and commit; Encordia then merges the item again. One per conflict, with no new gate and no new deliverable. Its LLM calls count in the Rework cost.
_Avoid_: auto-merge, rebase, fix-up, auto-fix, retry (Retry is something else)

**Step diff**:
The changes a step or an item left in its working directory between its diff base and its end (or now, while it works), frozen when it ends.
_Avoid_: patch, changeset, changes, delta

**Directory diff**:
The changes of a git working directory as it is now, between a base (the merge-base with the Default branch, or `HEAD`) and the directory's tree, Uncommitted files included; shown for a session's directory, and in a Step terminal behind its Step diff. Read on demand, never archived. It says what the directory holds, not what the session changed: a Workflow or another session working there is mixed in.
_Avoid_: session diff (it is not the session's own work), branch diff (it holds Uncommitted files too), patch

**Markdown preview**:
The rendered view of a Markdown file of a Step diff or a Directory diff, in its content at the diff's end: the new blob the diff names, else, for an added file, its patch.
_Avoid_: viewer, render, preview (alone)

**Diff base**:
The git tree of a unit's working directory, uncommitted changes included, recorded when it first starts and taken again only when its work is thrown away (a parallel item's renewed worktree).
_Avoid_: snapshot, checkpoint, baseline, stash

**Retry**:
Running a failed step again in a new session, from its prompt, the earlier session staying linked to the step. For a repeated step, a retry runs one failed item again, the done items kept. As opposed to a takeover, which resumes the failed session itself.
_Avoid_: rerun, restart, relaunch

**Resume**:
Putting a stopped workflow back in progress, so its steps continue from where the stop left them. Not to be confused with a Source resuming a session (`--resume`), which is how a gate refusal, a reopen or a takeover continues one session.
_Avoid_: restart, unpause, continue

**Cancel**:
The user closing a workflow for good. A workflow that is running or waiting is stopped first. No step of it can run again, and Resume, Retry and Takeover are refused. Its cost and time still count. It cannot be undone.
_Avoid_: abort, abandon, close, archive, discard, kill, delete. It is not a stop, which can be resumed.

**Template warning**:
What Encordia reports on a valid template without refusing it, with its line: in 6i, a step that uses the deprecated Step input. It never fails `template check`, a launch, a Retry or a Resume.
_Avoid_: lint, notice, deprecation error, Step warning (that one is on a step of a workflow that ran, kept in the Archive)

**Step warning**:
What Encordia reports on a step or an item without failing it: in 9c, an Effort that is not a Model variant of the model, the step having run with OpenCode's default configuration; in 12c, an Effort Copilot CLI refuses for the model, the step having run with the model's default reasoning level. Kept in the Archive, replaced at each new autonomous run of the unit's Source.
_Avoid_: error, failure (those fail the step), notice, alert (reserved for V2 alerts), Template warning (that one is on a template, before any run)

### Workflow statistics

**Step cost**:
What a step or an item cost: the cost of every LLM call of every session it ran (the current one and the earlier ones replaced by a Retry or a Resume), with all their agents, subagents included. For a repeated step, the sum of its items; for a Workflow, the sum of its steps. Shown with its breakdown by model and by token kind and its Cache hit rate.
_Avoid_: step price, workflow cost (that is the sum of the Step costs), usage

**Cache rewrite**:
An LLM call that reads less than 60 % of the Context size of the same agent's previous call on the same model, while its own Context size did not shrink. Shown in the Usage tab of a step and of an item with its tokens, its Rewrite cost and its Rewrite cause.
_Avoid_: cache miss, cache break, cache invalidation

**Cache lifetime**:
How long a Source's prompt cache survives without being read: 5 min for OpenCode, 30 min for Copilot CLI, 1 h for Claude Code and oh-my-pi.
_Avoid_: TTL (only for the provider's mechanism), expiry

**Rewrite cause**:
Why a Cache rewrite happened: `user` (the unit waited for the user, a question tool, or a tool the user approved in an interactive or taken-over unit), `tool` (with the tool: the longest tool of the gap outlived the Cache lifetime), `expired` (the gap outlived the Cache lifetime) or `unknown` (the gap did not).
_Avoid_: reason, origin

**Rewrite cost**:
The cost of a Cache rewrite: rewritten tokens × (cache write price − cache read price) from the Price history, whatever cost the Source recorded; `+?` when the model has no price.
_Avoid_: waste, cache cost

**Agent kind**:
What kind of agent a row of the Usage tab's "By Agent kind" table counts: "Main agent" (the root of a session), the type a Source gives a Subagent (`explore`, `general`…, as the Source writes it; a nested Subagent keeps its own type) or "untyped". One row per Agent kind and model.
_Avoid_: agent type (that is the field), role

**Rework cost**:
The part of a Step cost that came from replaced sessions (Retry, Resume) and from the work redone after a refused gate, a Takeover or a Conflict resolution: the cost of the earlier sessions, plus that of the current session's calls that started after the first refusal, Takeover or Conflict resolution, each call counted once. Unknown ("not recorded") for a gated step of a workflow launched before its Status history existed, since a refusal left no trace there.
_Avoid_: waste, retry cost

**Active time**:
The time during which at least one agent was working (an LLM call or a tool call in progress), overlapping intervals counted once. For an agent, it replaces the span between its first and last timestamps as its duration, which stays shown next to it.
_Avoid_: effective time, busy time, duration

**Elapsed time**:
From the start to the end of a step, an item or a workflow, or to now while it has not ended.
_Avoid_: total time, wall clock, span

**Waiting time**:
Elapsed time minus Active time, broken down by cause: gate, user, queue, stopped, other. For a workflow launched before its Status history existed, the whole of it is "not recorded". In a Step terminal, the "user" cause counts only the time the Agent turn had ended, not the agent's work; a Workflow whose Status history did not follow the Agent turn keeps its single "user" interval.
_Avoid_: idle time, pause

**Status history**:
The dated intervals during which a step or an item was running, resolving a merge conflict, waiting for its gate, waiting for the user (in a Step terminal: the Agent turn has ended), waiting for a place in the parallel queue or stopped, written by the engine in the same write as each status change.
_Avoid_: timeline (that is an agent's), log, events

### Triggers

**Trigger**:
A versioned file of a project (`.encordia/triggers/<name>.yaml`) that tells Encordia when to launch a Workflow of one Template (which may be an Included template; a Trigger may itself be an Included trigger), with which Workflow inputs and name. It does nothing on a machine until armed there.
_Avoid_: hook, schedule, automation, rule, watcher (Watching is indexing), event (that names SSE)

**Trigger kind**:
What a Trigger watches: cron, Workflow end, command or agent.
_Avoid_: type, source (a Source is a coding agent), sensor, plugin

**Arming**:
The user accepting a Trigger on one machine, as its file, its template, the directory of each of its skills (`SKILL.md` and every other text file) and its command script are now, together with the local choice of the Workflow directory or of a Workflow worktree and its Start point (no choice when the template has a Start ref: the Workflow worktree is always made at it); when the Trigger or its template comes from an Include, the Include commit is frozen too. Any later change to those texts makes the trigger "needs review" until it is armed again.
_Avoid_: enable, activate, allow, trust, subscribe

**Trigger check**:
One evaluation of an armed Trigger's condition: a cron due time is reached, a Workflow ends, its command runs, or its agent session runs. An agent's check is a session, counted out of workflow. It can also be a Manual check.
_Avoid_: poll, run, probe, scan, execution

**Manual check**:
A Trigger check the user asks for from the interface ("Check now") on an armed Trigger. For cron it produces an Occurrence at once; for command and agent it runs the check without waiting for the Next due time. A command or agent Trigger without `every` is checked only this way ("Manual only").
_Avoid_: fire, firing (that is the record of a decision), run now, trigger now, manual run, force

**Baseline check**:
The Trigger check made at Arming, which consumes the occurrences present at that time without launching anything.
_Avoid_: dry run, initial run, warm-up

**Occurrence**:
One thing a Trigger check found that may launch a Workflow: a key, an optional Subject and values.
_Avoid_: event, match, hit, signal

**Occurrence key**:
The stable identity of an Occurrence. Once consumed, it never launches again.
_Avoid_: id, cursor, dedup key

**Subject**:
What an Occurrence is about (a PR, or the ended Workflow). A Trigger has at most one Workflow running or waiting per Subject, and one launch consumes all the pending keys of its Subject.
_Avoid_: target, topic, scope

**Firing**:
What Encordia decided and recorded for one Occurrence: launched, deferred or refused.
_Avoid_: run, trigger event, launch (that is the Workflow's), execution

**Trigger check failure**:
A Trigger check that could not produce occurrences (missing program, timeout, unreadable output, no Marked reply). It is recorded on the Trigger without disarming it.
_Avoid_: error, Step warning, Template warning

**Last check**:
The latest finished Trigger check of the current Arming, with its date and its result: the Occurrences it found (possibly none), failed, or the Baseline check. For cron it is the latest due time reached; for Workflow end, the latest end of a Workflow of its template. It says whether it was a Manual check.
_Avoid_: last run, last poll, latest failure (that is a Trigger check failure), last fire

**Next due time**:
When Encordia will next make a Trigger check of an armed Trigger on its own: for cron, its next due time; for command and agent, the start of the latest check plus `every`, or "at once", or "after the current check". There is none for a manual-only Trigger (command or agent without `every`), for Workflow end, during the Trigger pause, or while the trigger needs review.
_Avoid_: next run, schedule, next poll, next fire, ETA

**Trigger pause**:
The global switch that suspends every Trigger check.
_Avoid_: disable, stop (Stop belongs to a Workflow), mute

### Includes

**Include**:
An entry of `.encordia/includes.yaml`: an alias, a Shared repository, a ref, and the templates and Triggers taken from it by file name.
_Avoid_: import, dependency, remote, submodule, library

**Shared repository**:
The git repository an Include names, organised like an Encordia project.
_Avoid_: library, upstream, common repo, remote

**Include cache**:
Encordia's local copy of the Shared repositories: one bare clone per Shared repository and one read-only extraction per commit.
_Avoid_: mirror, vendor, checkout, clone (alone)

**Included template** / **Included trigger**:
A template or a Trigger taken by name from a Shared repository by an Include.
_Avoid_: remote template, imported template, external

**Shared skill**:
A skill of a Shared repository, named `<alias>/<skill>` in `skills`.
_Avoid_: remote skill, external skill

**Include commit**:
The commit an Include's ref resolved to, frozen with a Workflow or an Arming.
_Avoid_: lock, pin, version

### Home

**Home**:
The home page of Encordia (`/`), which shows the Workflows in progress, the upcoming Triggers (the armed ones that have a Next due time) and the Activity of every project.
_Avoid_: dashboard, landing page, overview (that is a project page's tab)

**Period**:
The last N calendar days (7 or 30), today included, in the browser's time zone, from local midnight.
_Avoid_: window (reserved for the Context window and a Subscription window), range, timeframe

**Activity**:
The figures of a Period, every project together: the cost of the LLM calls dated in the Period, the sessions that made an LLM call in it, the Workflows launched in it.
_Avoid_: usage (that is a step's Usage tab), stats (that is a project's Stats tab)

### Web UI

**Theme**:
Which set of colours, light or dark, the web UI uses, chosen per browser: System (follows the operating system's preference), Light or Dark. The UI labels it "Theme", with the states System · Light · Dark.
_Avoid_: mode, dark mode, skin, appearance, color scheme (that is the CSS property)

### Agents

**Main agent**:
The agent the user talks to; the root of a session's agent tree. A session has exactly one.
_Avoid_: root agent, parent session

**Subagent**:
An agent spawned by another agent (the main agent or another subagent) to run a delegated task.
_Avoid_: child session, worker

**Sibling subagents**:
Subagents spawned by the same parent agent. Siblings are listed most recently started first; a parent is always listed before its own subagents.
_Avoid_: peers, batch (a batch is one spawn call, siblings may come from several)

**Agent id**:
The identifier a source gives an agent, unique within a session. Hex and UUID ids are shortened when displayed; other ids (oh-my-pi dotted ids, OpenCode `ses_…` ids) are displayed in full.
_Avoid_: agent name (that is the description)

**Agent graph**:
The view of a session where each agent is a node linked to the agent that spawned it.
_Avoid_: tree view, flow

### Agent content

**Timeline**:
The chronological sequence of an agent's prompts, replies, thinking, tool calls and tool results, in session file order, including abandoned branches and compaction summaries.
_Avoid_: transcript (that is one agent's file), conversation, history, messages

**Prompt**:
Text given to an agent: what the user typed to the main agent, or the task a parent agent gave a subagent.
_Avoid_: user message, input, query

**Reply**:
Text a model wrote back in an LLM call, as shown to the user; thinking is not part of the reply.
_Avoid_: answer, response, assistant message, completion

**Agent turn**:
What an agent does from a Prompt until it hands back: its LLM calls and its Tool calls, Subagents included. It is *in progress* as long as the Source has not recorded its end. It is *ended* when the Source records it: a Reply that calls no tool, an interruption or an error. A Source that writes no fact Encordia recognises leaves it *unknown*, treated as ended.
_Avoid_: turn (alone; already avoided for an LLM call), round, exchange, step

**Tool call**:
One request by an agent to run a tool, with the arguments it passed.
_Avoid_: tool use, function call, action

**Tool result**:
What a tool call returned to the agent; an error result carries the error text.
_Avoid_: tool output, tool response

### Distribution

**Update check**:
The check, when `serve` or `index` starts, of the latest published version of Encordia. It shows one stderr line with the command that updates it the way it was installed, at most once every 24 hours, and never updates anything itself.
_Avoid_: self-update, auto-update, version check

**Package channel**:
A repository from which a package manager installs and updates Encordia (the Homebrew tap `grousseldev/homebrew-tap` and the signed APT repository `grousseldev/apt`). The Release pipeline publishes every final Release to them.
_Avoid_: store, registry, distribution

### Fixtures

**Real fixture**:
A session actually produced by a coding agent, anonymized before being stored in `fixtures/`: same lines (for OpenCode, whose sessions are database rows, the same rows written as SQL text), structure, ids, timestamps and token usage as the original, with every free text and path replaced.
_Avoid_: real session (for the stored copy), sample, recording

**Synthetic fixture**:
A session file written by hand to mimic a source's on-disk format and exercise one scenario.
_Avoid_: fake session, mock

**Anonymization**:
Turning a real session into a real fixture by keeping only an allowlist of structural fields and replacing every other string with a placeholder that records only its length.
_Avoid_: redaction (for the whole process), scrubbing
