---
name: project-context-setup
description: "Set up, on any git repository, a Project context that agents and humans share without committing it: .encordia/context/ at the root of the main working tree, excluded by .git/info/exclude, with Context entries (one file per change, decision, ADR, release or incident, with its why) and a regenerated state.md, filled from recent history; moves an existing .context/ there; plus, once per machine, the global project-context skill and instructions and, when the repository uses Encordia, a local project-context-refresh template and trigger. Use when the user wants to add a Project context or project memory to a repository, or to replay this setup on another one."
---

# project-context-setup

Installs a **Project context** on one repository, then fills it from
recent history. Nothing is committed: no conflict to handle, and nothing
changes for the other contributors. Talk to the user in their language.

| Where | What | Scope |
|---|---|---|
| `~/.claude/skills/project-context/` | the skill that reads, writes, refreshes and checks a context, with `context-check.sh` and `context-pending.sh` | machine |
| `~/.claude/CLAUDE.md` (or `~/.config/opencode/AGENTS.md`) | a short section telling every session to read `.encordia/context/state.md` and to write an entry for its work | machine |
| `<main working tree>/.encordia/context/` | `README.md`, `state.md`, `skipped.md`, `tools.md`, `refs.md`, `entries/` | repository, excluded by `.git/info/exclude` |
| `.encordia/workflows/project-context-refresh.yaml`, `.encordia/triggers/project-context-refresh.yaml` | optional: catch-up run by Encordia, excluded the same way | repository |

`.encordia/context/` sits in the **main** working tree. A linked worktree (an
Encordia Workflow worktree included) does not have it: the skill and the
scripts find it through `git rev-parse --git-common-dir`. `.git/info/exclude`
is shared by all worktrees of a repository.

Principles to keep when adapting anything: store only what git and the
tracker do not say quickly (the why, the pitfalls); link, never copy; never
write volatile lists (open PRs, issues); write the entry when the work
exists; `state.md` is regenerated.

## 1. Machine (once)

Run `<this skill's dir>/install.sh --machine`. It links the two skills into
`~/.claude/skills/` (Claude Code and OpenCode read it) and says whether the
global instructions mention the context. On `todo`, show the user
`assets/global-instructions.md` and the file it would go to, and append it
after their go. OpenCode reads `~/.claude/CLAUDE.md` only when
`~/.config/opencode/AGENTS.md` does not exist. For Copilot CLI, offer the same
text in its own global instructions file.

## 2. Inspect the repository (read-only)

Find, without asking:

- The main working tree: `dirname "$(git rev-parse --path-format=absolute --git-common-dir)"`.
- An existing `.context/` (the former location, whose `journal/` directory is now `entries/`): `install.sh` moves it, see step 4. An existing `.encordia/context/`: never overwrite it; merge by hand.
- Domain docs: `CONTEXT.md`, an ADR directory (`docs/adr/`, `doc/adr/`,
  `adr/`, or grep for `adr`), a roadmap, a changelog, release tags.
- The host and tracker, from `git remote -v`: GitHub (`gh repo view --json
  nameWithOwner`, `gh auth status`), GitLab (`glab`) or none. `install.sh`
  writes `tools.md` (host and base URL, CLI, issue tracker, ADR directory,
  docs) and `refs.md` (the form of each kind of ref as a link) from the remote
  and the repository; check both, and the ADR directory it found. Without `gh`, the backfill reads
  `git log` and the tracker by hand, and `context-pending.sh` reports the
  missing PRs unavailable (it still checks `state.md`): say so.
- History size: `gh pr list --state merged --limit 200 --json number,mergedAt`.
- Encordia: `.encordia/workflows/`, the Sources and models its templates use,
  and whether `encordia` is on the `PATH`.
- The language of the repository's docs.

## 3. Plan, then wait (gate)

Show in one message what you will create, then ask at most four questions,
each with your recommended answer:

1. Backfill window (recommended: 30 days or the last 20 merged PRs, the
   smaller; longer only when the ADRs or a roadmap would leave the state
   empty).
2. Language of the entry text (recommended: the user's language; the front
   matter and the `**Why**` / `**Watch out**` labels stay in English, the
   scripts check them).
3. Encordia files (recommended: yes when `.encordia/` exists), with the
   Source and model of the refresh step (recommended: those of the
   repository's own templates).
4. Anything to leave out of the context (a private area, a client name).

Wait for the answers. Change nothing before.

## 4. Install

```
<this skill's dir>/install.sh <repository dir> --lang <language> [--encordia]
```

It creates `.encordia/context/README.md`, `state.md`, `skipped.md`,
`tools.md`, `refs.md` and `entries/` in the main working tree and adds `/.encordia/context/` to
`.git/info/exclude`. An existing `.context/` is moved there (`journal/`
becoming `entries/`) and its exclude line replaced. With `--encordia` it
copies the template and the trigger (the trigger runs `context-pending.sh` by
its absolute path) and excludes them, and reports with a `todo` line the old
`journal-refresh` template and trigger files and exclude lines: remove them,
and tell the user an armed `journal-refresh` Trigger turns `removed`, so
`project-context-refresh` must be armed. It never overwrites: for each `kept` line, show the difference with the asset and
merge only what the user approves. A `todo ... is tracked by git` line means
the exclusion does nothing: ask the user.

`tools.md` and `refs.md` are kept when they exist (a `kept` line); correct a
wrong detection by editing them. Entries written by the backfill link their refs as the
`project-context` skill says; existing entries are not rewritten.

Check that `git status --short` shows nothing new.

## 5. Backfill

Follow the Refresh section of the `project-context` skill, with
`context-pending.sh --since <start of the window>`:

- One entry per meaningful merged PR, grouping the PRs of one piece of work;
  none for bumps, typos and formatting.
- One `adr` entry per ADR accepted in the window, dated by its commit
  (`git log --diff-filter=A --format=%as -- <file>`); for older ADRs still in
  force, no entry: `state.md` lists them under "Decisions in force".
- One `release` entry per release tag in the window.
- More than 30 PRs: split them in batches and hand each batch to a subagent
  with the skill's Write rules, the absolute `.encordia/context/` path and the list of
  `areas` already used, then review their entries for consistent `areas` and
  duplicates.

Then regenerate `state.md` and run `context-check.sh` until it says `ok`.

## 6. Encordia (when agreed)

- Set the Source and model agreed in step 3 in the copied template; follow
  the `encordia-template` and `encordia-trigger` skills for any change.
- The template names no skill (`project-context` is global, not in the
  repository, and a template accepts only repository skills): its prompt
  asks the agent to load it.
- Never edit the repository's versioned templates for the Project context:
  the global instructions already ask every session, Workflow steps included,
  to write its entry.
- Run `encordia template check --project <main working tree>` (in the
  encordia repository: `cargo run -- template check --project <dir>`) until
  it says `ok`.
- Tell the user the trigger does nothing until armed on the project page,
  and that its Baseline check consumes the current state.

## 7. Report

Run `context-check.sh` and `context-pending.sh` one last time, then give:
the files created and kept; the entries written (count, kinds, window); what
`state.md` says in two lines; what is left to the user (global
instructions, arming the trigger). Never commit anything.
