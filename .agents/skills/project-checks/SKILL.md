---
name: project-checks
description: "Run encordia's checks the same way every time (cargo fmt, clippy, cargo test, and npm lint, test and build in web/ when web/ changed) with check.sh, and read its result. Use before any commit, after review fixes, and after a rebase."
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
last 40 lines of each failing log, and `RESULT: … on <sha> (clean)` (or
`+ uncommitted changes`). It exits `0` only when every check passes. Full
logs are in `$TMPDIR/encordia-checks/run.*/<check>.log` (one directory per
run, its path is in the `FAIL` line; kept when a check fails, removed when
all pass).

Several runs can start at once (parallel Workflows): they take turns on one
machine-wide lock, since the tests have time budgets that a loaded machine
breaks. A run that waits prints `- NOTE waiting for another check.sh`, then
looks again for a result recorded for its code while it waited. Waiting is
not a failure: the script has no wait limit and keeps its exit code for the
checks. While `RESULT` is missing, keep reading the output (loop above),
never kill the script, never run it a second time, never start the checks
by hand. More than 5 failing tests
are not re-run alone: the `FAIL` line says so with the load average, which
points at a busy machine rather than at the code. `CHECK_TEST_THREADS` sets
the test threads (default: half the cores).

A passing run records the exact code it checked (the git tree of the working
tree, uncommitted changes included). Run again on the same code, in any
worktree, the script answers at once with the recorded lines and
`RESULT: … reused: this exact code already passed`. Committing the checked
changes keeps the same code, so the result carries over to the commit.
`--force` runs the checks anyway.

## Running it

Every printed line except the `PASS`/`FAIL`/`SKIP`/`NOTE`/`RESULT` ones is
cut at 300 characters (`… [+N chars]`) and a failing log shows 30 lines at
most: the output is bounded, read it whole.

A run can outlast the tool timeout. Start it in the background (`shell` with
`background: true`), its output in a file, then poll in the foreground:

```
mkdir -p "$TMPDIR/encordia-checks" && .agents/skills/project-checks/check.sh --fix >"$TMPDIR/encordia-checks/out-${PWD##*/}.txt" 2>&1
```

```
for i in $(seq 40); do grep -q '^RESULT' "$TMPDIR/encordia-checks/out-${PWD##*/}.txt" && break; sleep 5; done; cat "$TMPDIR/encordia-checks/out-${PWD##*/}.txt"
```

The loop stops as soon as the `RESULT` line appears, after 200 s at most.
While `RESULT` is missing, run the loop again (not `check.sh`). Never end the
turn to wait for the completion notification.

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
- Whenever a step needs the checks, run the script: never reason about
  whether an earlier result still holds, the script knows and answers at
  once when nothing changed. Never use `--force` unless asked.
- In a deliverable, report the checks as one line, with the commit of the
  `RESULT` line, run after your last commit (so it says `clean`):
  ``Checks : PASS (fmt, clippy, test[, web]) sur `abc1234`[, flaky : <names>][, repris]``,
  or the failing ones. `repris` when the script reused a result.
