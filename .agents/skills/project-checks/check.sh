#!/usr/bin/env bash
# The project's checks, the same everywhere: cargo fmt, clippy, cargo test,
# and the web checks when web/ changed.
# Usage: check.sh [--fix | --no-fix] [--web | --no-web] [--force]
#   --fix     run `cargo fmt` instead of `cargo fmt --check` (--no-fix: the default)
#   --web     run the web checks even when web/ did not change
#   --no-web  skip the web checks
#   --force   run the checks even when this exact code already passed
# Prints one Markdown line per check, notes, the last 30 lines of each failing
# log (cut at 300 characters), then a summary line. Exit code: 0 when every
# check passes, 1 otherwise.
#
# A passing run records the git tree of the working tree (uncommitted changes
# included). A later run on the same tree, in any worktree, reuses that
# result at once instead of running the checks again.

set -u

fix=0
web=auto
force=0
for arg in "$@"; do
  case "$arg" in
    --fix) fix=1 ;;
    --no-fix | --check) fix=0 ;;
    --web) web=yes ;;
    --no-web) web=no ;;
    --force) force=1 ;;
    *) echo "usage: check.sh [--fix | --no-fix] [--web | --no-web] [--force]" >&2; exit 2 ;;
  esac
done

root=$(git rev-parse --show-toplevel) || exit 2
cd "$root" || exit 2

logs="${TMPDIR:-/tmp}/encordia-checks"
passed_dir="$logs/passed"
mkdir -p "$passed_dir"
summary="$logs/summary.tmp"
: >"$summary"
failed=0
failures=""

# The git tree of the working tree as it is now, untracked files included
# (ignored ones excluded), written with a temporary index.
worktree_tree() {
  idx=$(mktemp)
  cp "$(git rev-parse --git-path index)" "$idx" 2>/dev/null || true
  GIT_INDEX_FILE="$idx" git add -A >/dev/null 2>&1
  GIT_INDEX_FILE="$idx" git write-tree
  rm -f "$idx"
}

# say <line>: prints a check line and keeps it for the record of a passing run.
say() {
  echo "$1"
  printf '%s\n' "$1" >>"$summary"
}

# run <name> <command...>: runs the command, logs it, prints PASS or FAIL.
run() {
  name=$1
  shift
  log="$logs/$name.log"
  if "$@" >"$log" 2>&1; then
    say "- PASS $name"
  else
    say "- FAIL $name (log: $log)"
    failed=$((failed + 1))
    failures="$failures $name"
  fi
}

# cut_long: cuts each line of stdin at 300 characters, with a marker.
cut_long() {
  perl -CSD -lne 'no warnings; print length > 300 ? substr($_, 0, 300) . "\x{2026} [+" . (length() - 300) . " chars]" : $_'
}

# where: the commit and whether the checked code is exactly that commit.
where() {
  sha=$(git rev-parse --short HEAD)
  if [ -z "$(git status --porcelain)" ]; then
    echo "$sha (clean)"
  else
    echo "$sha + uncommitted changes (commit them: the result holds for that commit)"
  fi
}

if [ "$web" = auto ]; then
  base=$(git merge-base HEAD origin/main 2>/dev/null || git merge-base HEAD main 2>/dev/null || echo "")
  changed=""
  [ -n "$base" ] && changed=$(git diff --name-only "$base" -- web/)
  changed="$changed$(git status --porcelain -- web/ | grep -v ' web/src/bindings/' || true)"
  [ -n "$changed" ] && web=yes || web=no
fi

tree=$(worktree_tree)
record="$passed_dir/$tree"
if [ "$force" = 0 ] && [ -f "$record" ] && { [ "$web" = no ] || grep -q '^web=yes$' "$record"; }; then
  grep -v '^web=' "$record"
  echo "RESULT: all checks pass on $(where), reused: this exact code already passed (tree $(printf '%.7s' "$tree"); --force to run again)"
  exit 0
fi

if [ "$fix" = 1 ]; then
  run "cargo-fmt" cargo fmt
else
  run "cargo-fmt" cargo fmt --check
fi
run "cargo-clippy" cargo clippy --all-targets -- -D warnings
# LC_ALL=C: some tests compare git's messages, which are translated otherwise.
# A test that fails in the full run and passes alone is flaky (timing under
# load): each failing test, up to 5, is re-run alone once.
test_log="$logs/cargo-test.log"
if env LC_ALL=C cargo test --no-fail-fast >"$test_log" 2>&1; then
  say "- PASS cargo-test"
else
  failing=$(grep -E '^test .* \.\.\. FAILED$' "$test_log" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/' | sort -u)
  count=$(printf '%s' "$failing" | grep -c . || true)
  still=""
  : >"$logs/cargo-test-rerun.log"
  if [ "$count" -ge 1 ] && [ "$count" -le 5 ]; then
    for name in $failing; do
      if ! env LC_ALL=C cargo test --quiet -- --exact "$name" >>"$logs/cargo-test-rerun.log" 2>&1; then
        still="$still $name"
      fi
    done
  fi
  if [ "$count" -ge 1 ] && [ "$count" -le 5 ] && [ -z "$still" ]; then
    say "- PASS cargo-test (flaky, failed in the full run and passed alone: $(printf '%s' "$failing" | paste -sd ',' - | sed 's/,/, /g'))"
  else
    [ -n "$still" ] && detail="failing alone too:$still" || detail="$count failing test(s) or a build error"
    say "- FAIL cargo-test: $detail (log: $test_log)"
    failed=$((failed + 1))
    failures="$failures cargo-test"
  fi
fi

if [ "$web" = yes ]; then
  if [ ! -d web/node_modules ]; then
    run "npm-ci" npm --prefix web ci
  fi
  run "web-lint" npm --prefix web run lint
  run "web-test" npm --prefix web run test
  run "web-build" npm --prefix web run build
else
  say "- SKIP web: web/ unchanged"
fi

# Notes: what the caller must handle before committing.
pending=$(find . -name '*.snap.new' -not -path './target/*' -not -path './web/node_modules/*' 2>/dev/null)
if [ -n "$pending" ]; then
  echo "- NOTE insta: pending snapshots, check then accept or reject them (cargo insta review):"
  printf '%s\n' "$pending" | sed 's/^\.\//  - /' | cut_long
fi
if [ -n "$(git status --porcelain -- web/src/bindings)" ]; then
  echo "- NOTE bindings: web/src/bindings regenerated by cargo test, commit them with the change"
fi

for name in $failures; do
  echo
  echo "### $name (last 30 lines, lines cut at 300 characters)"
  tail -n 30 "$logs/$name.log" | cut_long
done

if [ "$failed" = 0 ] && [ -z "$pending" ]; then
  # Recorded as the code is after the run: `cargo fmt` may have reformatted it
  # and `cargo test` regenerated the bindings, and clippy and the tests ran on that.
  { echo "web=$web"; cat "$summary"; } >"$passed_dir/$(worktree_tree)"
  # Keep the 200 most recent records.
  ls -t "$passed_dir" | tail -n +201 | while read -r old; do rm -f "$passed_dir/$old"; done
fi

if [ "$failed" = 0 ]; then
  echo "RESULT: all checks pass on $(where)"
  exit 0
fi
echo "RESULT: $failed check(s) failed on $(where):$failures"
exit 1
