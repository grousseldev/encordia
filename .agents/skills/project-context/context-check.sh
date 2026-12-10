#!/usr/bin/env bash
# Checks the format of the local project context: the Context entries and the
# state file. Prints one "path:line: message" per problem and exits 1 when
# there is one. Run it from anywhere in the repository, a linked worktree
# included.
#
#   context-check.sh
#
# The context is <main working tree>/.encordia/context (PROJECT_CONTEXT_DIR overrides).

set -uo pipefail

if [ -n "${PROJECT_CONTEXT_DIR:-}" ]; then
  ctx="$PROJECT_CONTEXT_DIR"
else
  ctx="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.encordia/context"
fi
ENTRIES_DIR="$ctx/entries"
STATE_FILE="$ctx/state.md"
MAX_ENTRY_LINES="${MAX_ENTRY_LINES:-40}"
MAX_STATE_LINES="${MAX_STATE_LINES:-150}"

errors=0
fail() {
  echo "$1"
  errors=$((errors + 1))
}

if [ ! -d "$ENTRIES_DIR" ]; then
  fail "$ENTRIES_DIR: missing directory"
fi

for f in "$ENTRIES_DIR"/*.md; do
  [ -e "$f" ] || continue
  name=$(basename "$f")
  [ "$name" = "README.md" ] && continue

  if ! printf '%s' "$name" | grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2}-[a-z0-9]+(-[a-z0-9]+)*\.md$'; then
    fail "$f:1: name must be YYYY-MM-DD-<slug>.md (slug in a-z, 0-9, -)"
    continue
  fi

  out=$(awk -v file="$f" -v fdate="${name:0:10}" -v maxlines="$MAX_ENTRY_LINES" '
    NR == 1 { if ($0 != "---") { print file ":1: must start with a --- front matter line"; bad = 1; exit } ; infm = 1; next }
    infm && $0 == "---" { infm = 0; fmend = NR; next }
    infm {
      if ($0 ~ /^date:/) { d = $0; sub(/^date:[ ]*/, "", d); hasdate = 1; if (d != fdate) print file ":" NR ": date " d " differs from the file name " fdate }
      else if ($0 ~ /^kind:/) { k = $0; sub(/^kind:[ ]*/, "", k); sub(/[ ]*#.*$/, "", k); haskind = 1
        if (k !~ /^(change|decision|adr|release|incident|milestone)$/) print file ":" NR ": kind must be change, decision, adr, release, incident or milestone" }
      else if ($0 ~ /^refs:/) { r = $0; sub(/^refs:[ ]*/, "", r); hasrefs = 1
        if (r !~ /^\[.*[^ ].*\]$/) print file ":" NR ": refs must be a non-empty [list]" }
      else if ($0 ~ /^(areas|milestone|author):/) { }
      else if ($0 ~ /^[a-z_]+:/) { kk = $0; sub(/:.*/, "", kk); print file ":" NR ": unknown front matter key " kk }
      next
    }
    !infm && fmend { if ($0 ~ /[^ ]/) body++; if ($0 ~ /^\*\*Why\*\*:/) why = 1 }
    END {
      if (bad) exit
      if (!fmend) { print file ":1: front matter is not closed by ---"; exit }
      if (!hasdate) print file ":1: missing date"
      if (!haskind) print file ":1: missing kind"
      if (!hasrefs) print file ":1: missing refs"
      if (!body) print file ":" fmend ": empty body"
      if (k ~ /^(change|decision|adr|incident)$/ && !why) print file ":" fmend ": missing a **Why**: line"
      if (NR > maxlines) print file ":" NR ": " NR " lines, keep an entry under " maxlines
    }' "$f")
  if [ -n "$out" ]; then
    while IFS= read -r line; do fail "$line"; done <<EOF
$out
EOF
  fi
done

if [ ! -f "$STATE_FILE" ]; then
  fail "$STATE_FILE: missing file"
else
  if ! sed -n '2,5p' "$STATE_FILE" | grep -qE '^generated: ([0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2}))$'; then
    fail "$STATE_FILE:1: front matter must hold generated: YYYY-MM-DDTHH:MM:SSZ (RFC 3339, UTC)"
  fi
  lines=$(wc -l <"$STATE_FILE" | tr -d ' ')
  if [ "$lines" -gt "$MAX_STATE_LINES" ]; then
    fail "$STATE_FILE:$lines: $lines lines, keep it under $MAX_STATE_LINES"
  fi
fi

if [ "$errors" -gt 0 ]; then
  echo "context-check: $errors problem(s)"
  exit 1
fi
echo "context-check: ok"
