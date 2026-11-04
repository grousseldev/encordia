//! The Worktree removal (milestone 6n, ADR 0041): the user asking vibetrace
//! to remove one of a project's worktrees with `git worktree remove`, run
//! from the project's root. The branch is kept. Which path may be removed is
//! the route's business: it only passes one taken from the project's list.

use std::path::Path;

use crate::git::Git;
use crate::worktree;

/// Removes the worktree `path` of the repository rooted at `root`, then the
/// project's folder `<root>/<project id>` it leaves empty when `path` was
/// directly under the Session worktree root or the Workflow worktree root;
/// the parent of a worktree anywhere else is never touched, and a tidy-up
/// that fails is ignored. No branch is deleted. Runs `git`: call it off the
/// async runtime.
pub fn remove(
    git: &Git,
    root: &Path,
    path: &Path,
    project_id: i64,
    data_roots: [&Path; 2],
) -> anyhow::Result<()> {
    git.remove_worktree(root, path)?;
    let project_id = project_id.to_string();
    if data_roots
        .iter()
        .any(|data_root| path.parent() == Some(data_root.join(&project_id).as_path()))
    {
        worktree::remove_empty_project_dir(path);
    }
    Ok(())
}
