---
name: project-checks
description: "Run vibetrace's checks the same way every time (cargo fmt, clippy, cargo test, and npm lint, test and build in web/ when web/ changed) with check.sh, and read its result. Use before any commit, after review fixes, and after a rebase."
---

# project-checks

The checks CI runs, in one command, from the repository root:

```
.agents/skills/project-checks/check.sh --fix   # before a commit: formats the code
.agents/skills/project-checks/check.sh         # to verify only (after a rebase)
```

It runs `cargo fmt` (`--check` without `--fix`), `cargo clippy --all-targets
-- -D warnings` and `cargo test`. When `web/` changed since the merge base with
`origin/main` (or in the working tree), it also runs `npm run lint`,
`npm run test` and `npm run build` in `web/`, after `npm ci` when
`web/node_modules` is missing (a fresh worktree). `--web` and `--no-web`
force that choice.

It prints one line per check (`- PASS`, `- FAIL`, `- SKIP`), then notes, the
last 40 lines of each failing log, and `RESULT: …`. It exits `0` only when
every check passes. Full logs are in `$TMPDIR/vibetrace-checks/<check>.log`.

## Rules

- Never run these checks one by one by hand, and never replace one with a
  lighter command: the script is the definition of "checks green".
- Never commit while `RESULT` is not `all checks pass`. Fix, then re-run the
  whole script.
- A test that fails in the full run may be flaky (timing under load). Re-run
  it alone once (`LC_ALL=C cargo test <test name>`). If it passes alone and
  your change cannot affect it, report it as `flaky: <test name>` next to the
  check line and go on; never skip, ignore or edit it to get green. If it
  fails again, it is a real failure.
- `NOTE insta`: new snapshots are pending. Read each `.snap.new` and check it
  against the expected behaviour (never accept one blindly), then
  `cargo insta accept` (or `cargo insta reject` and fix the code), and re-run.
  List the accepted snapshots in your deliverable.
- `NOTE bindings`: the ts-rs bindings changed; commit them with the change
  that caused them (CI fails on stale bindings).
- In a deliverable, report the checks as one line:
  `Checks : PASS (fmt, clippy, test[, web])`, or the failing ones.
