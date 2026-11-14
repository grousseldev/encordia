#!/usr/bin/env bash
# Preflight of a vibetrace workflow: is the repository ready to start?
# Usage: preflight.sh [--tests]
# Prints one Markdown line per check, then a summary line.
# Exit code: 0 when every check passes, 1 otherwise.
# Changes nothing in the working tree: the only write is `git fetch origin main`,
# which updates the remote-tracking ref.

set -u

run_tests=0
for arg in "$@"; do
  case "$arg" in
    --tests) run_tests=1 ;;
    *) echo "usage: preflight.sh [--tests]" >&2; exit 2 ;;
  esac
done

root=$(git rev-parse --show-toplevel 2>/dev/null) || {
  echo "- FAIL git: not inside a git working tree"
  exit 1
}
cd "$root" || exit 1

failed=0
pass() { echo "- PASS $1: $2"; }
fail() { echo "- FAIL $1: $2"; failed=$((failed + 1)); }

# Issue tracker configuration.
if [ -f docs/agents/issue-tracker.md ]; then
  pass "issue-tracker" "docs/agents/issue-tracker.md present"
else
  fail "issue-tracker" "docs/agents/issue-tracker.md missing (see docs/workflow.md)"
fi

# GitHub CLI.
if ! command -v gh >/dev/null 2>&1; then
  fail "gh" "gh not on PATH"
elif gh_user=$(gh api user --jq .login 2>/dev/null); then
  pass "gh" "authenticated as $gh_user"
else
  fail "gh" "not authenticated: run gh auth login"
fi

# Clean working tree, untracked files included.
dirty=$(git status --porcelain)
if [ -z "$dirty" ]; then
  pass "clean-tree" "nothing to commit"
else
  count=$(printf '%s\n' "$dirty" | wc -l | tr -d ' ')
  files=$(printf '%s\n' "$dirty" | head -5 | sed 's/^...//' | paste -sd ',' - | sed 's/,/, /g')
  fail "clean-tree" "$count changed or untracked file(s): $files (commit, stash or discard them)"
fi

# On main, or detached at the commit a Workflow worktree starts from, and at origin/main.
branch=$(git symbolic-ref --quiet --short HEAD 2>/dev/null || echo "")
if [ -n "$branch" ] && [ "$branch" != "main" ]; then
  fail "on-main" "on branch $branch (run git switch main)"
else
  [ -z "$branch" ] && where="detached HEAD (Workflow worktree)" || where="branch main"
  pass "on-main" "$where"
fi

if ! git fetch --quiet origin main 2>/dev/null; then
  fail "up-to-date" "git fetch origin main failed (network or remote)"
else
  head_sha=$(git rev-parse HEAD)
  origin_sha=$(git rev-parse origin/main)
  behind=$(git rev-list --count HEAD..origin/main)
  ahead=$(git rev-list --count origin/main..HEAD)
  if [ "$head_sha" = "$origin_sha" ]; then
    pass "up-to-date" "HEAD = origin/main ($(git rev-parse --short HEAD))"
  else
    fail "up-to-date" "$ahead ahead, $behind behind origin/main (run git pull --ff-only, or start from origin/main)"
  fi
fi

# Tests on the base, so that later failures are ours.
if [ "$run_tests" = 1 ]; then
  log="${TMPDIR:-/tmp}/vibetrace-preflight-tests.log"
  # LC_ALL=C: some tests compare git's messages, which are translated otherwise.
  if LC_ALL=C cargo test --quiet --no-fail-fast >"$log" 2>&1; then
    passed=$(grep -E '^test result:' "$log" | sed -E 's/.* ([0-9]+) passed.*/\1/' | paste -sd+ - | bc)
    pass "cargo-test" "${passed:-0} passed"
  else
    names=$(grep -E '^test .* FAILED$' "$log" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' | head -5 | paste -sd ',' - | sed 's/,/, /g')
    fail "cargo-test" "failing: ${names:-see the log} (log: $log)"
  fi
  # cargo test regenerates the ts-rs bindings: stale ones show up as changes.
  if [ -n "$(git status --porcelain -- web/src/bindings)" ]; then
    fail "bindings" "cargo test changed web/src/bindings: the bindings on main are stale"
  fi
fi

if [ "$failed" = 0 ]; then
  echo "RESULT: all checks pass"
  exit 0
fi
echo "RESULT: $failed check(s) failed"
exit 1
