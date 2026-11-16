#!/usr/bin/env bash
# Bring the repository back to main once a workflow's PR is merged.
# Usage:
#   cleanup.sh plan  <branch> <pr>
#   cleanup.sh apply <branch> <pr> [--remove-worktree] [--force-worktree]
#                                  [--force-branch] [--delete-remote]
# `plan` changes nothing and says what `apply` would do. Each `apply` flag is
# an action the maintainer approved. Prints Markdown lines, then RESULT.
# Exit code: 0 done, 1 a step failed, 2 usage, 3 the PR is not merged.

set -u

usage() {
  echo "usage: cleanup.sh plan|apply <branch> <pr> [--remove-worktree] [--force-worktree] [--force-branch] [--delete-remote]" >&2
  exit 2
}

[ $# -ge 3 ] || usage
mode=$1 branch=$2 pr=$3
shift 3
case "$mode" in plan | apply) ;; *) usage ;; esac

remove_wt=0 force_wt=0 force_branch=0 delete_remote=0
for arg in "$@"; do
  case "$arg" in
    --remove-worktree) remove_wt=1 ;;
    --force-worktree) remove_wt=1 force_wt=1 ;;
    --force-branch) force_branch=1 ;;
    --delete-remote) delete_remote=1 ;;
    *) usage ;;
  esac
done

state=$(gh pr view "$pr" --json state --jq .state 2>/dev/null)
if [ "$state" != "MERGED" ]; then
  echo "- FAIL pr: #$pr is ${state:-unreadable}, not MERGED"
  echo "RESULT: PR not merged, nothing done"
  exit 3
fi
echo "- PASS pr: #$pr merged"

git_dir=$(git rev-parse --path-format=absolute --git-dir) || exit 1
common_dir=$(git rev-parse --path-format=absolute --git-common-dir) || exit 1
here=$(git rev-parse --show-toplevel)
main_dir=$(git worktree list --porcelain | sed -n '1s/^worktree //p')

if [ "$git_dir" = "$common_dir" ]; then
  location=repo
  echo "- INFO location: main repository $main_dir"
else
  location=worktree
  echo "- INFO location: linked worktree $here (main repository: $main_dir)"
  leftovers=$(git -C "$here" status --porcelain)
  if [ -n "$leftovers" ]; then
    echo "- INFO worktree-leftovers: removing it needs --force-worktree:"
    printf '%s\n' "$leftovers" | head -10 | sed 's/^/  /'
  else
    echo "- INFO worktree-leftovers: none"
  fi
fi

main_branch=$(git -C "$main_dir" symbolic-ref --quiet --short HEAD 2>/dev/null || echo "(detached)")
main_dirty=$(git -C "$main_dir" status --porcelain)
echo "- INFO main-repository: on $main_branch, $([ -n "$main_dirty" ] && echo "with local changes" || echo "clean")"
if [ "$location" = worktree ] && [ "$main_branch" != "main" ]; then
  echo "- INFO main-update: $main_dir stays on $main_branch, main is updated without checkout"
fi

if git ls-remote --exit-code --heads origin "$branch" >/dev/null 2>&1; then
  remote_exists=1
  echo "- INFO remote-branch: origin/$branch still exists (delete it with --delete-remote)"
else
  remote_exists=0
  echo "- INFO remote-branch: already deleted on origin"
fi

if [ "$mode" = plan ]; then
  echo "RESULT: plan only, nothing changed"
  exit 0
fi

failed=0
step_fail() { echo "- FAIL $1"; failed=$((failed + 1)); }

# Leave the worktree first: it cannot be removed, nor its branch deleted, while in use.
cd "$main_dir" || exit 1

worktree_kept=0
if [ "$location" = worktree ]; then
  if [ "$remove_wt" = 1 ]; then
    if [ "$force_wt" = 1 ]; then
      git worktree remove --force "$here" && echo "- DONE worktree: removed $here (forced)" || step_fail "worktree: git worktree remove --force refused"
    else
      git worktree remove "$here" && echo "- DONE worktree: removed $here" || step_fail "worktree: removal refused (leftover files?), needs --force-worktree"
    fi
  else
    worktree_kept=1
    echo "- SKIP worktree: kept $here"
  fi
fi

if [ "$location" = repo ]; then
  # The work was done here, on the branch to delete: come back to main.
  if [ "$main_branch" != "main" ]; then
    if [ -n "$main_dirty" ]; then
      step_fail "switch: $main_dir has local changes on $main_branch, not switching to main"
      echo "RESULT: $failed step(s) failed"
      exit 1
    fi
    git switch --quiet main && echo "- DONE switch: main" || step_fail "switch: git switch main failed"
  fi
  git pull --quiet --ff-only && echo "- DONE pull: main fast-forwarded to $(git rev-parse --short HEAD)" || step_fail "pull: git pull --ff-only failed"
elif [ "$main_branch" = "main" ]; then
  # The main repository is on main: update it in place.
  git pull --quiet --ff-only && echo "- DONE pull: main fast-forwarded to $(git rev-parse --short HEAD)" || step_fail "pull: git pull --ff-only failed in $main_dir (local changes in the way, or main diverged)"
else
  # The main repository is the maintainer's own checkout, on another branch:
  # never switch it, update main without checking it out.
  if git fetch --quiet origin main:main; then
    echo "- DONE main: updated to $(git rev-parse --short main) without checkout, $main_dir left on $main_branch"
  else
    step_fail "main: git fetch origin main:main refused (main diverged from origin, or checked out in another worktree)"
  fi
fi
git fetch --quiet --prune && echo "- DONE fetch: pruned" || step_fail "fetch: git fetch --prune failed"

if ! git show-ref --verify --quiet "refs/heads/$branch"; then
  echo "- SKIP local-branch: $branch does not exist"
elif [ "$worktree_kept" = 1 ]; then
  echo "- SKIP local-branch: $branch kept, the worktree still holds it"
elif [ "$force_branch" = 1 ]; then
  git branch -D "$branch" >/dev/null && echo "- DONE local-branch: deleted $branch (forced)" || step_fail "local-branch: git branch -D failed"
elif git branch -d "$branch" >/dev/null 2>&1; then
  echo "- DONE local-branch: deleted $branch"
else
  step_fail "local-branch: $branch is not fully merged (the PR was rebased or squashed), needs --force-branch"
fi

if [ "$remote_exists" = 1 ] && [ "$delete_remote" = 1 ]; then
  git push --quiet origin --delete "$branch" && echo "- DONE remote-branch: deleted origin/$branch" || step_fail "remote-branch: deletion failed"
elif [ "$remote_exists" = 1 ]; then
  echo "- SKIP remote-branch: origin/$branch kept"
fi

git worktree prune
status=$(git status --short --branch | head -1)
changes=$(git status --porcelain)
echo "- INFO final-status: $status, $([ -z "$changes" ] && echo "clean" || echo "with local changes"), main at $(git rev-parse --short main)"

if [ "$failed" = 0 ]; then
  echo "RESULT: done"
  exit 0
fi
echo "RESULT: $failed step(s) failed"
exit 1
