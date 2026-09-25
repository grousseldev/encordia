# Fixtures

Synthetic session files that mimic the on-disk layout of each source. They are
used by the snapshot tests (`cargo test`, review with `cargo insta review`).

- `claude-code/projects/…` mirrors `~/.claude/projects/…`.

When you add a real session here, **anonymize it first** (paths, prompts,
code, secrets). Keep fixtures small: one scenario per file.
