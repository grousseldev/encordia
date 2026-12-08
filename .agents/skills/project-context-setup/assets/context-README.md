# Local project context

Local to this machine: excluded from git by `.git/info/exclude`, never
committed. Linked worktrees use this directory too (the `project-journal`
skill finds it through `git rev-parse --git-common-dir`).

- `state.md`: the summary to read first, regenerated from the journal.
- `skipped.md`: merged PRs deliberately left without an entry.
- `journal/`: one file per event that matters for whoever works on the
  repository next: a change, a decision, an ADR, a release, an incident, a
  milestone. It keeps **why** things are the way they are and **what to
  watch out for**; the diff, the issue and the ADR keep the detail.
- How to write, refresh and check: the `project-journal` skill.
- Open PRs, issues and CI status are never written here: ask `gh`.

Entry text language: @LANG@.

## Entry format

File `journal/<YYYY-MM-DD>-<slug>.md`:

```markdown
---
date: 2026-12-08
kind: change          # change | decision | adr | release | incident | milestone
refs: [PR#531, issue#522, ADR-0056]
areas: [terminals, copilot]   # optional
milestone: 12b                # optional
---
Copilot CLI sessions can be launched and resumed from a Terminal.

**Why**: Copilot has no runtime state file, so the session id is chosen up front.
**Watch out**: a session opened by `/new`, `/fork` or `/resume` is not followed.
```

- `**Why**:` is required for `change`, `decision`, `adr` and `incident`.
- Under 40 lines, usually under 10.
