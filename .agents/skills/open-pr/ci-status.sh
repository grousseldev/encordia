#!/usr/bin/env bash
# The GitHub Actions result of a PR's head commit, telling a job that failed
# from a job GitHub never started (free-tier quota, billing, spending limit):
# such a job ends with no step run.
# Usage: ci-status.sh <pr>
# Prints one Markdown line per job, then RESULT.
# Exit code: 0 CI passed, 1 CI failed, 3 CI unavailable (no job started or no run).

set -u

[ $# -eq 1 ] || { echo "usage: ci-status.sh <pr>" >&2; exit 2; }
pr=$1

head=$(gh pr view "$pr" --json headRefOid --jq .headRefOid) || exit 2

# The runs can take a little while to appear after the push.
runs=""
for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
  runs=$(gh run list --commit "$head" --json databaseId --jq '.[].databaseId')
  [ -n "$runs" ] && break
  sleep 10
done
if [ -z "$runs" ]; then
  echo "- NONE ci: no GitHub Actions run for $(printf '%.7s' "$head")"
  echo "RESULT: CI unavailable (no run)"
  exit 3
fi

passed=0 failed=0 not_started=0
for run in $runs; do
  gh run watch "$run" --interval 20 >/dev/null 2>&1
  jobs=$(gh run view "$run" --json jobs --jq '.jobs[] | "\(.conclusion)\t\(.steps | length)\t\(.name)"')
  while IFS="$(printf '\t')" read -r conclusion steps name; do
    [ -z "$name" ] && continue
    if [ "$steps" = 0 ]; then
      echo "- NOT-STARTED $name"
      not_started=$((not_started + 1))
    elif [ "$conclusion" = success ] || [ "$conclusion" = skipped ]; then
      echo "- PASS $name"
      passed=$((passed + 1))
    else
      echo "- FAIL $name ($conclusion, run $run)"
      failed=$((failed + 1))
    fi
  done <<EOF
$jobs
EOF
done

if [ "$failed" -gt 0 ]; then
  echo "RESULT: CI failed ($failed job(s))"
  exit 1
fi
if [ "$passed" = 0 ]; then
  echo "RESULT: CI unavailable (no job started: GitHub Actions quota or billing)"
  exit 3
fi
if [ "$not_started" -gt 0 ]; then
  echo "RESULT: CI partial ($passed passed, $not_started not started)"
  exit 3
fi
echo "RESULT: CI passed"
exit 0
