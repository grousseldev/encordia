#!/usr/bin/env bash
# Says what the local project context is missing. Read-only: runs gh and git,
# writes nothing. Run it from anywhere in the repository, a linked worktree
# included.
#
#   context-pending.sh [--since YYYY-MM-DD] [--stale-days N] [--occurrence]
#
# The context is <main working tree>/.encordia/context (PROJECT_CONTEXT_DIR overrides).
#
# The CLI comes from "- CLI: gh|glab|none" in <context>/tools.md. Only gh is
# queried; with glab, none, an unknown CLI or a missing tools.md, the missing
# PRs are reported unavailable and only the state.md staleness is checked.
#
# Missing PRs: PRs merged since --since (default: the date of the oldest
# entry) that neither an entry nor skipped.md references, as PR#<n> or as
# issue#<k> for an issue the PR closes, with no no-context label, not by a bot,
# and whose title does not
# match CONTEXT_SKIP_TITLE (dependency bumps).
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
  stat -f %m "$1" 2>/dev/null || stat -c %Y "$1"
}

if [ -z "$since" ]; then
  since=$(entries | sort | head -1 | cut -c1-10)
fi
if [ -z "$since" ]; then
  echo "no entry yet: give --since YYYY-MM-DD" >&2
  exit 2
fi

cli=$(sed -n 's/^[-*][[:space:]]*CLI:[[:space:]]*\([A-Za-z]*\).*/\1/p' "$ctx/tools.md" 2>/dev/null | head -1 | tr 'A-Z' 'a-z')
available=false
if [ "$cli" = gh ] && command -v gh >/dev/null 2>&1; then
  available=true
fi

missing=""
if $available; then
  # A backslash inside a jq string literal starts an escape: double it.
  skip_re=${CONTEXT_SKIP_TITLE//\\/\\\\}

  referenced=$(cat "$entries_dir"/*.md "$ctx/skipped.md" 2>/dev/null | grep -oE '(PR|issue)#[0-9]+' | sort -u || true)

  # One line per candidate PR: its number, then the issues it closes.
  candidates=$(gh pr list --state merged --search "merged:>=$since" --limit 500 \
    --json number,title,author,labels,closingIssuesReferences \
    --jq ".[]
      | select(.author.is_bot | not)
      | select([.labels[].name] | index(\"no-context\") | not)
      | select(.title | test(\"$skip_re\") | not)
      | ([.number] + [.closingIssuesReferences[].number] | map(tostring) | join(\" \"))")

  missing=""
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
    echo "missing PRs: unavailable (CLI: ${cli:-none}; needs gh installed and "- CLI: gh" in tools.md)"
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
