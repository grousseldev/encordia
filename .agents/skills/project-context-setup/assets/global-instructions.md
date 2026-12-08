## Local project context
Some repositories keep a local, untracked project context in `.context/` at
the root of their main working tree. From a linked worktree, it is at
`"$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.context"`.
When it exists:
- Read its `state.md` before working. Grep its `journal/` by `refs:` or
  `areas:`, never read it whole.
- When work of yours lands (a PR opened, a decision, an ADR, a release, an
  incident), add one entry following the `project-journal` skill.
- Never create `.context/` in a linked worktree, never stage or commit it.
