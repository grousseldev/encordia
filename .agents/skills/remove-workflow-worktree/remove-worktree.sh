#!/usr/bin/env bash
# Remove the Workflow worktree this script runs in, when it is safe to.
# Usage: remove-worktree.sh
# Prints one Markdown line per check, then RESULT.
# Exit code: 0 removed or deliberately kept, 1 the removal itself failed.
# Never touches the main repository, a worktree outside workflow-worktrees/,
# a worktree with uncommitted files or with commits no branch or remote holds.

set -u

here=$(git rev-parse --show-toplevel 2>/dev/null) || {
  echo "- FAIL git: not inside a git working tree"
  echo "RESULT: failed, nothing removed"
  exit 1
}
git_dir=$(git rev-parse --path-format=absolute --git-dir) || exit 1
common_dir=$(git rev-parse --path-format=absolute --git-common-dir) || exit 1
main_dir=$(git worktree list --porcelain | sed -n '1s/^worktree //p')

keep() {
  echo "- KEEP $1: $2"
  echo "RESULT: kept, nothing removed"
  exit 0
}

if [ "$git_dir" = "$common_dir" ]; then
  keep "location" "main repository $main_dir, never removed"
fi
case "$here" in
  */encordia/workflow-worktrees/*) echo "- PASS location: Workflow worktree $here" ;;
  *) keep "location" "$here is not a Workflow worktree (not under workflow-worktrees/)" ;;
esac

dirty=$(git status --porcelain)
if [ -n "$dirty" ]; then
  count=$(printf '%s\n' "$dirty" | wc -l | tr -d ' ')
  keep "clean-tree" "$count changed or untracked file(s): $(printf '%s\n' "$dirty" | head -5 | sed 's/^...//' | paste -sd, -)"
fi
echo "- PASS clean-tree: nothing to commit"

lost=$(git rev-list --count HEAD --not --branches --remotes 2>/dev/null || echo 0)
if [ "$lost" != "0" ]; then
  keep "commits" "$lost commit(s) of HEAD are on no branch and no remote, removing the worktree would lose them"
fi
echo "- PASS commits: every commit of HEAD is on a branch or a remote"

cd "$main_dir" || exit 1
if git worktree remove "$here" 2>&1; then
  echo "- PASS removed: $here"
  rmdir "$(dirname "$here")" 2>/dev/null || true
  echo "RESULT: removed"
else
  echo "- FAIL removed: git worktree remove refused $here"
  echo "RESULT: failed, worktree kept"
  exit 1
fi
