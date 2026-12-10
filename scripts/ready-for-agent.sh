#!/usr/bin/env bash
# Lists the open GitHub issues that carry ready-for-agent, for the ready-for-agent trigger.
# One JSON line per issue on stdout (logs go to stderr). Read-only.
#
# The key is the issue number: an issue launches feature-impl once. Only the
# issues assigned to this machine's git user are listed, so that two machines
# armed on the same repository never implement the same issue. The user is
# github.user from the git config, else user.name (it must be the GitHub login).

set -euo pipefail

user="$(git config --get github.user || git config --get user.name || true)"
if [ -z "$user" ]; then
  echo "ready-for-agent: no github.user or user.name in the git config" >&2
  exit 1
fi

gh issue list --state open --label ready-for-agent --assignee "$user" --limit 100 \
  --json number,title \
  --jq '.[] | {key: "\(.number)", subject: (.number | tostring), values: {title: .title}} | tojson'
