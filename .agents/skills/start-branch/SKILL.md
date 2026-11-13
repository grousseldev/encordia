---
name: start-branch
description: "Create the working branch of a vibetrace workflow from the current HEAD, with the repository's naming convention (<type>/<issue>-<slug>). Used by the branch step of this repository's workflows."
disable-model-invocation: true
---

# start-branch

The step's prompt gives the type and where the issue number comes from.

1. Read the issue title: `gh issue view <n> --json title --jq .title`.
2. Build the name `<type>/<n>-<slug>`:
   - `type`: a Conventional Commits type (`feat`, `fix`, `chore`, `docs`,
     `refactor`).
   - `slug`: 2 to 5 lowercase words taken from the issue title, ASCII only,
     joined by `-`, 40 characters at most, without the milestone or a
     "Spec:" prefix. `Spec: show the Last check of a Trigger` gives
     `trigger-last-check`.
3. `git switch -c <name>` from the current HEAD. It works on a detached HEAD
   (a Workflow worktree): do not switch to `main` first, do not pull.
4. If the branch already exists, or HEAD is not clean, change nothing and
   answer `Statut : BLOQUÉ`.

## Deliverable

```
Statut : OK — branche créée
## Branche
`feat/424-interactive-unit-agent-turn`
## Issue
#424 https://github.com/grousseldev/vibetrace/issues/424
```
