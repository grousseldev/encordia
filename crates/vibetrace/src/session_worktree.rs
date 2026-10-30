//! The Session worktree (ADR 0029): a git worktree vibetrace creates on
//! request for a new session, on a new branch `vibetrace/session/<slug>`
//! that starts at the Default branch, in
//! `<session worktree root>/<project id>/<slug>`. Nothing here removes or
//! merges one: once its session runs, the user owns it.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::git::Git;
use crate::project;

/// What every Session worktree's branch name starts with.
const BRANCH_PREFIX: &str = "vibetrace/session/";

/// The longest name a Session worktree takes.
const MAX_SLUG_LEN: usize = 60;

/// Why a Session worktree was not created.
#[derive(Debug)]
pub enum Refusal {
    /// The project or the machine cannot give one: `422`.
    Unprocessable(String),
    /// The name is taken: `409`.
    Conflict(String),
    /// Git failed on a request that looked fine: `500`.
    Failed(anyhow::Error),
}

/// A Session worktree [`create`] made: its directory and its branch.
#[derive(Debug)]
pub struct SessionWorktree {
    pub dir: PathBuf,
    pub branch: String,
}

/// A name as the request gave it, checked as a slug: letters, digits, `-`,
/// `_` and `.`, starting with a letter or a digit, no `..`, not ending
/// with `.` or `.lock`, at most 60 characters, so that it is one path
/// component and a valid git branch name. Blank is `Ok(None)`: the slug is
/// then a timestamp ([`timestamp_slug`]). `Err` is a readable message.
pub fn validate_slug(raw: &str) -> Result<Option<String>, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let invalid = |why: &str| Err(format!("worktree name {name:?} is not a valid slug: {why}"));
    if name.chars().count() > MAX_SLUG_LEN {
        return invalid(&format!("at most {MAX_SLUG_LEN} characters"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return invalid("only letters, digits, `-`, `_` and `.` are allowed");
    }
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return invalid("it must start with a letter or a digit");
    }
    if name.contains("..") || name.ends_with('.') || name.ends_with(".lock") {
        return invalid("it must not contain `..` or end with `.` or `.lock`");
    }
    Ok(Some(name.to_string()))
}

/// The slug of a Session worktree given no name: the UTC time, to the
/// second.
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

/// Creates the Session worktree `slug` of the project `project_id` rooted
/// at `root`: its directory. In this order, a refusal is: one of
/// [`require_work_tree`]'s, the repository has no Default branch
/// (`origin/HEAD`, `origin/main`, `origin/master`, as of the last fetch;
/// nothing is fetched), then the directory or the branch is taken. Every
/// refusal happens before anything is written. Runs `git`: call it off the
/// async runtime.
pub fn create(
    git: &Git,
    root: Option<&Path>,
    session_worktree_root: &Path,
    project_id: i64,
    slug: &str,
) -> Result<SessionWorktree, Refusal> {
    let root = require_work_tree(git, root, "a Session worktree")?;
    let default_branch = git
        .default_branch_ref(root, &git.read_budget())
        .map_err(Refusal::Failed)?
        .ok_or_else(|| {
            Refusal::Unprocessable(
                "the repository has no Default branch (origin/HEAD, origin/main or origin/master): a Session worktree starts from it".to_string(),
            )
        })?;

    let project_dir = session_worktree_root.join(project_id.to_string());
    let dir = project_dir.join(slug);
    if dir.symlink_metadata().is_ok() {
        return Err(Refusal::Conflict(format!(
            "the directory {} already exists",
            dir.display()
        )));
    }
    let branch = format!("{BRANCH_PREFIX}{slug}");
    if git.branch_exists(root, &branch) {
        return Err(Refusal::Conflict(format!(
            "the branch {branch} already exists"
        )));
    }

    std::fs::create_dir_all(&project_dir)
        .map_err(|err| Refusal::Failed(anyhow::Error::new(err)))?;
    if let Err(err) = git.add_worktree_from_ref(root, &branch, &dir, &default_branch) {
        // The project's directory, if it holds no other Session worktree.
        let _ = std::fs::remove_dir(&project_dir);
        return Err(Refusal::Failed(err));
    }
    Ok(SessionWorktree { dir, branch })
}

/// Removes the Session worktree `worktree`, as [`create`] returned it, and
/// its branch: only for a launch whose Terminal failed to start right after
/// [`create`], so that it leaves nothing behind. Nothing else removes a
/// Session worktree. A removal that fails is logged, never returned: the
/// launch's own error is the answer. Runs `git`: call it off the async
/// runtime.
pub fn discard(git: &Git, root: &Path, worktree: &SessionWorktree) {
    if let Err(err) = git.remove_worktree_force(root, &worktree.dir) {
        tracing::warn!(
            "cannot remove the Session worktree {}: {err:#}",
            worktree.dir.display()
        );
    }
    if let Err(err) = git.delete_branch_force(root, &worktree.branch) {
        tracing::warn!(
            "cannot delete the Session worktree branch {}: {err:#}",
            worktree.branch
        );
    }
    // The project's directory, once it holds no Session worktree.
    if let Some(project_dir) = worktree.dir.parent() {
        let _ = std::fs::remove_dir(project_dir);
    }
}
