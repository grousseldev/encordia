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
-- -D warnings` and `cargo test --no-fail-fast`. A test that fails in that
run is re-run alone once (up to 5 of them): when they all pass alone, the
line is `- PASS cargo-test (flaky, …: <names>)`, since they only fail under
load; a test that fails alone too is a real `FAIL`. When `web/` changed
since the merge base with `origin/main` (or in the working tree), it also
runs `npm run lint`,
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
- Flaky tests are handled by the script: never re-run tests or the script
  by hand to get green, never skip, ignore or edit a flaky test. Report the
  flaky names the script gives. If your change touches the code a flaky test
  covers, treat it as a real failure.
- `NOTE insta`: new snapshots are pending. Read each `.snap.new` and check it
  against the expected behaviour (never accept one blindly), then
  `cargo insta accept` (or `cargo insta reject` and fix the code), and re-run.
  List the accepted snapshots in your deliverable.
- `NOTE bindings`: the ts-rs bindings changed; commit them with the change
  that caused them (CI fails on stale bindings).
- Run the script once per state of the code: run it again only after a
  change (a fix, a commit, a rebase), never to confirm a result.
- In a deliverable, report the checks as one line, with the commit that
  holds exactly the checked code (`git rev-parse --short HEAD` once
  committed, nothing changed since the run):
  ``Checks : PASS (fmt, clippy, test[, web]) sur `abc1234`[, flaky : <names>]``,
  or the failing ones. A later step reuses that result when HEAD is still
  that commit.
