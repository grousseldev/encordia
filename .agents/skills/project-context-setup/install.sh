#!/usr/bin/env bash
# Installs the local project context. Never overwrites a file: an existing
# one is kept and reported, the agent merges it by hand.
#
#   install.sh --machine
#       Once per machine: links the project-journal and project-context-setup
#       skills into ~/.claude/skills (read by Claude Code and OpenCode) and
#       says whether the global instructions mention the local project context.
#
#   install.sh <repository dir> [--lang <language>] [--encordia]
#       Once per repository: creates .context/ at the root of its main working
#       tree (also from a linked worktree), excludes it in .git/info/exclude
#       and, with --encordia, adds the local journal-refresh template and
#       trigger, excluded the same way.
#
# Prints one line per action: "created", "kept (exists)", "linked",
# "excluded", "ok" or "todo".

set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd -P)"
assets="$here/assets"
journal_skill="$(cd "$here/../project-journal" && pwd -P)"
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
  for skill in project-journal project-context-setup; do
    real="$(cd "$here/../$skill" && pwd -P)"
    if [ -e "$global_skills/$skill" ]; then
      echo "kept ~/.claude/skills/$skill (exists)"
    else
      ln -s "$real" "$global_skills/$skill"
      echo "linked ~/.claude/skills/$skill -> $real"
    fi
  done
  found=false
  for f in "$HOME/.claude/CLAUDE.md" "$HOME/.config/opencode/AGENTS.md"; do
    if [ -f "$f" ] && grep -q '^## Local project context' "$f"; then
      echo "ok ${f/#$HOME/~} mentions the local project context"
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
  echo "bare repository: no main working tree to hold .context/" >&2
  exit 2
fi
root="$(dirname "$common")"
today="$(date +%Y-%m-%d)"
pending="$global_skills/project-journal/journal-pending.sh"
if [ ! -e "$pending" ]; then
  pending="$journal_skill/journal-pending.sh"
fi

# copy <asset> <path under the main working tree>
copy() {
  local src="$assets/$1" dest="$root/$2"
  if [ -e "$dest" ]; then
    echo "kept $2 (exists)"
    return
  fi
  mkdir -p "$(dirname "$dest")"
  sed -e "s|@TODAY@|$today|g" -e "s|@LANG@|$lang|g" -e "s|@JOURNAL_PENDING@|$pending|g" "$src" >"$dest"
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

copy context-README.md .context/README.md
copy state.md .context/state.md
copy skipped.md .context/skipped.md
mkdir -p "$root/.context/journal"
exclude /.context/ .context

if $encordia; then
  copy encordia/workflows/journal-refresh.yaml .encordia/workflows/journal-refresh.yaml
  copy encordia/triggers/journal-refresh.yaml .encordia/triggers/journal-refresh.yaml
  exclude /.encordia/workflows/journal-refresh.yaml .encordia/workflows/journal-refresh.yaml
  exclude /.encordia/triggers/journal-refresh.yaml .encordia/triggers/journal-refresh.yaml
fi
