#!/usr/bin/env bash
# Installs the local project context. Never overwrites a file: an existing
# one is kept and reported, the agent merges it by hand.
#
#   install.sh --machine
#       Once per machine: links the project-context and project-context-setup
#       skills into ~/.claude/skills (read by Claude Code and OpenCode) and
#       says whether the global instructions mention the Project context.
#
#   install.sh <repository dir> [--lang <language>] [--encordia]
#       Once per repository: creates .encordia/context/ at the root of its main
#       working tree (also from a linked worktree) and excludes it in
#       .git/info/exclude. An existing .context/ is moved there (journal/
#       becomes entries/) and its exclude line replaced. With --encordia, adds
#       the local project-context-refresh template and trigger, excluded the
#       same way, and reports the old journal-refresh files and exclude lines.
#
# Prints one line per action: "created", "moved", "replaced", "kept (exists)",
# "linked", "excluded", "ok" or "todo".

set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd -P)"
assets="$here/assets"
context_skill="$(cd "$here/../project-context" && pwd -P)"
global_skills="$HOME/.claude/skills"

machine=false
target=""
lang="English"
encordia=false
while [ $# -gt 0 ]; do
  case "$1" in
    --machine) machine=true; shift ;;
    --lang) lang="$2"; shift 2 ;;
    --encordia) encordia=true; shift ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) target="$1"; shift ;;
  esac
done

if $machine; then
  mkdir -p "$global_skills"
  for skill in project-context project-context-setup; do
    real="$(cd "$here/../$skill" && pwd -P)"
    if [ -e "$global_skills/$skill" ]; then
      echo "kept ~/.claude/skills/$skill (exists)"
    else
      ln -s "$real" "$global_skills/$skill"
      echo "linked ~/.claude/skills/$skill -> $real"
    fi
  done
  if [ -L "$global_skills/project-journal" ]; then
    echo "todo remove ~/.claude/skills/project-journal (renamed project-context)"
  fi
  found=false
  for f in "$HOME/.claude/CLAUDE.md" "$HOME/.config/opencode/AGENTS.md"; do
    if [ -f "$f" ] && grep -q '^## Project context' "$f"; then
      echo "ok ${f/#$HOME/~} mentions the Project context"
      found=true
    elif [ -f "$f" ] && grep -q '^## Local project context' "$f"; then
      echo "todo replace the Local project context section of ${f/#$HOME/~} with assets/global-instructions.md"
      found=true
    fi
  done
  if ! $found; then
    echo "todo add assets/global-instructions.md to ~/.claude/CLAUDE.md (or ~/.config/opencode/AGENTS.md when it exists: OpenCode then ignores ~/.claude/CLAUDE.md)"
  fi
  exit 0
fi

if [ -z "$target" ] || [ ! -d "$target" ]; then
  echo "usage: install.sh --machine | install.sh <repository dir> [--lang <language>] [--encordia]" >&2
  exit 2
fi
common="$(git -C "$target" rev-parse --path-format=absolute --git-common-dir)"
if [ "$(git -C "$target" rev-parse --is-bare-repository)" = "true" ]; then
  echo "bare repository: no main working tree to hold .encordia/context/" >&2
  exit 2
fi
root="$(dirname "$common")"
now="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
pending="$global_skills/project-context/context-pending.sh"
if [ ! -e "$pending" ]; then
  pending="$context_skill/context-pending.sh"
fi

# copy <asset> <path under the main working tree>
copy() {
  local src="$assets/$1" dest="$root/$2"
  if [ -e "$dest" ]; then
    echo "kept $2 (exists)"
    return
  fi
  mkdir -p "$(dirname "$dest")"
  sed -e "s|@NOW@|$now|g" -e "s|@LANG@|$lang|g" -e "s|@CONTEXT_PENDING@|$pending|g" "$src" >"$dest"
  echo "created $2"
}

# exclude <pattern> <path under the main working tree>
exclude() {
  local file="$common/info/exclude"
  mkdir -p "$common/info"
  touch "$file"
  if git -C "$root" ls-files --error-unmatch "$2" >/dev/null 2>&1; then
    echo "todo $2 is tracked by git: exclusion has no effect, untrack it or keep it versioned"
  elif grep -qxF "$1" "$file"; then
    echo "ok $1 already excluded"
  else
    printf '%s\n' "$1" >>"$file"
    echo "excluded $1 in .git/info/exclude"
  fi
}

# move_old: moves the files of an old .context/ to .encordia/context/ without
# overwriting, journal/ becoming entries/.
move_old() {
  local old="$root/.context" rel dest
  [ -d "$old" ] || return 0
  while IFS= read -r f; do
    rel="${f#"$old"/}"
    case "$rel" in journal/*) dest=".encordia/context/entries/${rel#journal/}" ;; *) dest=".encordia/context/$rel" ;; esac
    if [ -e "$root/$dest" ]; then
      echo "kept $dest (exists), .context/$rel stays in place"
    else
      mkdir -p "$(dirname "$root/$dest")"
      mv "$f" "$root/$dest"
      echo "moved .context/$rel -> $dest"
    fi
  done < <(find "$old" -type f)
  find "$old" -depth -type d -empty -delete
  if [ -d "$old" ]; then
    echo "todo .context/ still holds files that were not moved: merge them by hand"
  else
    echo "removed empty .context/"
  fi
}

# replace_exclude <old line> <new line>: swaps a line of .git/info/exclude.
replace_exclude() {
  local file="$common/info/exclude"
  [ -f "$file" ] || return 0
  grep -qxF "$1" "$file" || return 0
  if grep -qxF "$2" "$file"; then
    grep -vxF "$1" "$file" >"$file.new" || true
  else
    awk -v old="$1" -v new="$2" '$0 == old { print new; next } { print }' "$file" >"$file.new"
  fi
  mv "$file.new" "$file"
  echo "replaced $1 by $2 in .git/info/exclude"
}

mkdir -p "$root/.encordia/context"
move_old
replace_exclude /.context/ /.encordia/context/
copy context-README.md .encordia/context/README.md
copy state.md .encordia/context/state.md
copy skipped.md .encordia/context/skipped.md
mkdir -p "$root/.encordia/context/entries"
exclude /.encordia/context/ .encordia/context

if $encordia; then
  copy encordia/workflows/project-context-refresh.yaml .encordia/workflows/project-context-refresh.yaml
  copy encordia/triggers/project-context-refresh.yaml .encordia/triggers/project-context-refresh.yaml
  exclude /.encordia/workflows/project-context-refresh.yaml .encordia/workflows/project-context-refresh.yaml
  exclude /.encordia/triggers/project-context-refresh.yaml .encordia/triggers/project-context-refresh.yaml
  for old in workflows triggers; do
    if [ -e "$root/.encordia/$old/journal-refresh.yaml" ]; then
      echo "todo remove .encordia/$old/journal-refresh.yaml (renamed project-context-refresh; an armed Trigger turns removed, arm the new one)"
    fi
    if grep -qxF "/.encordia/$old/journal-refresh.yaml" "$common/info/exclude" 2>/dev/null; then
      echo "todo remove the /.encordia/$old/journal-refresh.yaml line from .git/info/exclude"
    fi
  done
fi
