## Project context
Some repositories keep a local, untracked Project context in
`.encordia/context/` at the root of their main working tree. From a linked
worktree, it is at
`"$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.encordia/context"`.
When it exists:
- Read its `state.md` before working. Grep its `entries/` by `refs:` or
  `areas:`, never read them whole.
- When work of yours lands (a PR opened, a decision, an ADR, a release, an
  incident), add one entry following the `project-context` skill.
- Never create `.encordia/context/` in a linked worktree, never stage or
  commit it.
