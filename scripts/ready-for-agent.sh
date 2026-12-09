#!/usr/bin/env bash
# Lists the open GitHub issues that carry ready-for-agent, for the ready-for-agent trigger.
# One JSON line per issue on stdout (logs go to stderr). Read-only.
#
# The key is the issue number: an issue launches feature-impl once.

set -euo pipefail

gh issue list --state open --label ready-for-agent --limit 100 \
  --json number,title \
  --jq '.[] | {key: "\(.number)", subject: (.number | tostring), values: {title: .title}} | tojson'
