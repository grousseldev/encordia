# Fixtures

Session files that mimic the on-disk layout of each source. They are used
by the snapshot tests (`cargo test`, review with `cargo insta review`).

- `claude-code/projects/…` mirrors `~/.claude/projects/…`.
- `omp/sessions/…` mirrors `~/.omp/agent/sessions/…`.
- `templates/` is a synthetic repository for `template check`: templates
  under `.vibetrace/workflows/` (one valid, the others invalid by error
  family) and stub skills under `.agents/skills/` and `.claude/skills/`.
- Two kinds: **synthetic** fixtures, written by hand for one scenario, and
  **real** fixtures, anonymized from a session actually produced by an
  agent (see `CONTEXT.md`). Add a real one with the `anonymise-trace` skill
  (`.agents/skills/anonymise-trace/SKILL.md`); never write a real session's
  files here by hand.

When you add a real fixture, **anonymize it first** (paths, prompts, code,
secrets): the `anonymise-trace` skill does this. Keep fixtures small: one
scenario per synthetic file; a real fixture is kept whole (no line
dropped).
