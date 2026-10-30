//! What the worktrees vibetrace creates on request for a project share: the
//! Session worktree (ADR 0029, [`crate::session_worktree`]) and the Workflow
//! worktree (ADR 0032, [`crate::workflow_worktree`]). Both live in
//! `<their root>/<project id>/<slug>`, start with the same checks and are
//! refused for the same reasons.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::git::Git;
use crate::project;

/// Why a worktree was not created.
#[derive(Debug)]
pub enum Refusal {
    /// The project or the machine cannot give one: `422`.
    Unprocessable(String),
    /// What it would start from or where it would go is taken or not
    /// usable: `409`.
    Conflict(String),
    /// Git failed on a request that looked fine: `500`.
    Failed(anyhow::Error),
}

/// The UTC time, to the second: the slug of a worktree given no name, or
/// the start of one.
pub fn timestamp_slug(now: DateTime<Utc>) -> String {
    now.format("%Y%m%d-%H%M%S").to_string()
}

/// The checks every worktree vibetrace creates for a project starts with,
/// `what` naming it in the messages (`a Session worktree`): the project's
/// root, once `git` is on the `PATH`, the project has a root and a git
/// repository, and the root is a git working tree (not a bare repository:
/// the reason its Repository status gives, so the web, which reads that
/// status, refuses it too). Each is `Refusal::Unprocessable` with its own
/// message, and nothing is written. Runs `git`: call it off the async
/// runtime.
pub fn require_work_tree<'a>(
    git: &Git,
    root: Option<&'a Path>,
    what: &str,
) -> Result<&'a Path, Refusal> {
    if !git.is_available() {
        return Err(Refusal::Unprocessable(format!(
            "`git` was not found: {what} needs it, and it must be on the PATH of the shell that started `vibetrace serve`"
        )));
    }
    let Some(root) = root else {
        return Err(Refusal::Unprocessable(format!(
            "the project has no root directory: {what} needs a git repository"
        )));
    };
    if !project::has_repository(root) {
        return Err(Refusal::Unprocessable(format!(
            "the project {} has no git repository: {what} needs one",
            root.display()
        )));
    }
    if !git.is_work_tree(root).map_err(Refusal::Failed)? {
        return Err(Refusal::Unprocessable(format!(
            "the project {} is not a git working tree (a bare repository): {what} needs one",
            root.display()
        )));
    }
    Ok(root)
}

/// The directory of the worktree `slug` of the project `project_id` under
/// `worktree_root`, or `Refusal::Conflict` when it is taken (any entry, a
/// symlink included). Writes nothing.
pub fn free_dir(worktree_root: &Path, project_id: i64, slug: &str) -> Result<PathBuf, Refusal> {
    let dir = worktree_root.join(project_id.to_string()).join(slug);
    if dir.symlink_metadata().is_ok() {
        return Err(Refusal::Conflict(format!(
            "the directory {} already exists",
            dir.display()
        )));
    }
    Ok(dir)
}

/// Makes the worktree `dir` ([`free_dir`]) with `add`, its project's
/// directory created first; when `add` fails, that directory is removed
/// again if it holds no other worktree.
pub fn add(dir: &Path, add: impl FnOnce() -> anyhow::Result<()>) -> Result<(), Refusal> {
    if let Some(project_dir) = dir.parent() {
        std::fs::create_dir_all(project_dir)
            .map_err(|err| Refusal::Failed(anyhow::Error::new(err)))?;
    }
    add().map_err(|err| {
        remove_empty_project_dir(dir);
        Refusal::Failed(err)
    })
}

/// Removes the project's directory of the worktree `dir` once it holds no
/// worktree; a directory that still holds one is kept.
pub fn remove_empty_project_dir(dir: &Path) {
    if let Some(project_dir) = dir.parent() {
        let _ = std::fs::remove_dir(project_dir);
    }
}
