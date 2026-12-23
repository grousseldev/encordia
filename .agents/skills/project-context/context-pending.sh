#!/usr/bin/env bash
# Says what the local project context is missing. Read-only: runs gh or glab
# and git, writes nothing. Run it from anywhere in the repository, a linked worktree
# included.
#
#   context-pending.sh [--since YYYY-MM-DD] [--stale-days N] [--occurrence]
#
# The context is <main working tree>/.encordia/context (PROJECT_CONTEXT_DIR overrides).
#
# The CLI comes from "- CLI: gh|glab|none" in <context>/tools.md. gh lists
# pull requests; glab (with jq) lists merge requests, which entries also
# write PR#<n>. With none, an unknown CLI, a missing tools.md, a missing CLI
# or a failing call (not authenticated, not a GitLab repository), the missing
# PRs are reported unavailable, with no partial list, and only the state.md
# staleness is checked.
#
# Missing PRs: PRs (or merge requests) merged since --since (default: the date
# of the oldest entry) that neither an entry nor skipped.md references, as
# PR#<n> or as issue#<k> for an issue it closes, with no no-context label, not
# by a bot, and whose title does not match CONTEXT_SKIP_TITLE (dependency
# bumps).
#
# Stale state: entries modified after state.md, the oldest of them at least
# --stale-days old (default 7).
#
# Default output: a human report. With --occurrence: nothing when there is
# nothing to do, otherwise one JSON line for an Encordia command trigger in
# structured mode (value: prs, the missing PR numbers or "none"). Logs go to
# stderr.

set -euo pipefail

if [ -n "${PROJECT_CONTEXT_DIR:-}" ]; then
  ctx="$PROJECT_CONTEXT_DIR"
else
  ctx="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.encordia/context"
fi
entries_dir="$ctx/entries"
state="$ctx/state.md"
CONTEXT_SKIP_TITLE="${CONTEXT_SKIP_TITLE:-^(chore|build|ci)\(deps}"

since=""
stale_days=7
occurrence=false
while [ $# -gt 0 ]; do
  case "$1" in
    --since) since="$2"; shift 2 ;;
    --stale-days) stale_days="$2"; shift 2 ;;
    --occurrence) occurrence=true; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ ! -d "$entries_dir" ]; then
  echo "no project context at $ctx: run the project-context-setup skill" >&2
  exit 2
fi

entries() {
  ls "$entries_dir" | grep -E '^[0-9]{4}-[0-9]{2}-[0-9]{2}-.*\.md$' || true
}

mtime() {
  stat -c %Y "$1" 2>/dev/null || stat -f %m "$1"
}

if [ -z "$since" ]; then
  since=$(entries | sort | head -1 | cut -c1-10)
fi
if [ -z "$since" ]; then
  echo "no entry yet: give --since YYYY-MM-DD" >&2
  exit 2
fi

cli=$(sed -n 's/^[-*][[:space:]]*CLI:[[:space:]]*\([A-Za-z]*\).*/\1/p' "$ctx/tools.md" 2>/dev/null | head -1 | tr 'A-Z' 'a-z' || true)
available=false
case "$cli" in
  gh) command -v gh >/dev/null 2>&1 && available=true ;;
  glab) command -v glab >/dev/null 2>&1 && command -v jq >/dev/null 2>&1 && available=true ;;
esac

# One line per candidate PR or merge request: its number, then the issues it
# closes. Fails (non-zero) when the CLI fails.
list_gh() {
  # A backslash inside a jq string literal starts an escape: double it.
  local skip_re=${CONTEXT_SKIP_TITLE//\\/\\\\}
  gh pr list --state merged --search "merged:>=$since" --limit 500 \
    --json number,title,author,labels,closingIssuesReferences \
    --jq ".[]
      | select(.author.is_bot | not)
      | select([.labels[].name] | index(\"no-context\") | not)
      | select(.title | test(\"$skip_re\") | not)
      | ([.number] + [.closingIssuesReferences[].number] | map(tostring) | join(\" \"))"
}

list_glab() {
  local page=1 json iids iid closes count older
  while :; do
    json=$(glab mr list --merged --order merged_at --sort desc --per-page 100 --page "$page" --output json) || return 1
    count=$(jq 'length' <<<"$json") || return 1
    iids=$(jq -r --arg since "$since" --arg skip "$CONTEXT_SKIP_TITLE" '.[]
      | select((.merged_at // "") >= $since)
      | select(((.author.bot // false) or ((.author.username // "") | test("(^|[-_])bot($|_)"))) | not)
      | select([(.labels // [])[] | if type == "object" then .name else . end] | index("no-context") | not)
      | select(.title | test($skip) | not)
      | .iid' <<<"$json") || return 1
    for iid in $iids; do
      if printf '%s\n' "$referenced" | grep -qx "PR#$iid"; then
        echo "$iid"
        continue
      fi
      closes=$(glab api "projects/:id/merge_requests/$iid/closes_issues?per_page=100" | jq -r '[.[].iid] | map(tostring) | join(" ")') || return 1
      echo "$iid $closes"
    done
    older=$(jq --arg since "$since" '[.[] | select(.merged_at != null and .merged_at < $since)] | length' <<<"$json") || return 1
    # Newest first: the range is exhausted on a short page or one reaching
    # before since. Past the page cap it is not: no partial list.
    if [ "$count" -lt 100 ] || [ "$older" -gt 0 ]; then
      return 0
    fi
    [ "$page" -lt 5 ] || return 1
    page=$((page + 1))
  done
}

missing=""
if $available; then
  referenced=$(cat "$entries_dir"/*.md "$ctx/skipped.md" 2>/dev/null | grep -oE '(PR|issue)#[0-9]+' | sort -u || true)

  if ! candidates=$(list_"$cli"); then
    available=false
  fi
fi

if $available; then
  while read -r n issues; do
    [ -n "$n" ] || continue
    covered=false
    if printf '%s\n' "$referenced" | grep -qx "PR#$n"; then
      covered=true
    fi
    for k in $issues; do
      if printf '%s\n' "$referenced" | grep -qx "issue#$k"; then
        covered=true
      fi
    done
    if ! $covered; then
      missing="$missing $n"
    fi
  done <<<"$candidates"
  missing=$(printf '%s\n' $missing | sort -n | tr '\n' ' ' | sed 's/ *$//')
fi

new_count=0
oldest=""
newest=""
for f in "$entries_dir"/*.md; do
  [ -e "$f" ] || continue
  case "$(basename "$f")" in [0-9][0-9][0-9][0-9]-*) ;; *) continue ;; esac
  if [ ! -f "$state" ] || [ "$f" -nt "$state" ]; then
    new_count=$((new_count + 1))
    t=$(mtime "$f")
    if [ -z "$oldest" ] || [ "$t" -lt "$oldest" ]; then oldest="$t"; fi
    if [ -z "$newest" ] || [ "$t" -gt "$newest" ]; then newest="$t"; fi
  fi
done

stale=false
if [ -n "$oldest" ] && [ $(( ($(date +%s) - oldest) / 86400 )) -ge "$stale_days" ]; then
  stale=true
fi

if ! $occurrence; then
  echo "context: $ctx"
  echo "since: $since"
  if $available; then
    echo "missing PRs: ${missing:-none}"
  else
    echo "missing PRs: unavailable (CLI: ${cli:-none}; needs "- CLI: gh" or "- CLI: glab" in tools.md, that CLI installed and working, plus jq for glab)"
  fi
  echo "entries not in state.md yet: $new_count (stale: $stale)"
  exit 0
fi

if [ -z "$missing" ] && ! $stale; then
  exit 0
fi

state_t=""
if [ -f "$state" ]; then state_t=$(mtime "$state"); fi
key="context@$(printf '%s|%s|%s' "$missing" "$newest" "$state_t" | shasum | cut -c1-12)"
printf '{"key":"%s","subject":"context","values":{"prs":"%s"}}\n' "$key" "${missing:-none}"
