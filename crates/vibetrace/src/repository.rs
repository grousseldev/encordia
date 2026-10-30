//! The Repository status of a Project's directories (milestone 6f, spec
//! #191, ADR 0015): read from git each time it is asked for, never stored,
//! never written to the repository. A directory git cannot be read in is
//! `unavailable` with its reason; reading never fails.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};

use serde::Serialize;
use vibetrace_core::repository::{
    DefaultBranch, GitOperation, Head, LastCommit, StartPoint, UncommittedFile, Upstream,
    parse_local_branches, parse_status, start_point,
};

use crate::git::Git;
use crate::project;

/// Whether a directory's Repository status could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RepositoryState {
    Available,
    Unavailable,
}

/// Where the repository stands in one directory of a Project: one element
/// of what `GET /api/projects/{project_id}/repository` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RepositoryStatus {
    /// The worktree's name; for the root, the last component of its path.
    pub name: String,
    pub path: String,
    pub state: RepositoryState,
    /// Why the directory cannot be read: set when `unavailable`.
    pub reason: Option<String>,
    /// Null when `unavailable`.
    pub head: Option<Head>,
    /// How far the branch is from its upstream, as of the last fetch: null
    /// when `unavailable`, for a detached `HEAD` and for a branch that
    /// tracks nothing.
    pub upstream: Option<Upstream>,
    /// How far `HEAD` is from the Default branch, as of the last fetch: null
    /// when `unavailable`, for an unborn `HEAD` and when the repository
    /// knows no Default branch.
    pub default_branch: Option<DefaultBranch>,
    /// In git's order; `[]` when `unavailable`.
    pub files: Vec<UncommittedFile>,
    /// The git operation in progress; null when none, and when `unavailable`.
    pub operation: Option<GitOperation>,
    /// Null for an unborn `HEAD`, and when `unavailable`.
    pub last_commit: Option<LastCommit>,
}

impl RepositoryStatus {
    fn unavailable(name: String, path: &Path, reason: String) -> RepositoryStatus {
        RepositoryStatus {
            name,
            path: path.to_string_lossy().into_owned(),
            state: RepositoryState::Unavailable,
            reason: Some(reason),
            head: None,
            upstream: None,
            default_branch: None,
            files: Vec::new(),
            operation: None,
            last_commit: None,
        }
    }
}

/// The Repository status of a Project's `root`, named after the last
/// component of its path. Runs `git`: call it off the async runtime. The
/// reasons it is unavailable, in the order they are checked: the directory
/// is gone, it holds no git repository (no git command is run, so a plain
/// directory nested in a repository never shows the outer one), `git` is
/// not on the `PATH`, it is a bare repository, or a git command failed
/// (git's message).
pub fn read_root(git: &Git, root: &Path) -> RepositoryStatus {
    let name = root
        .file_name()
        .map_or_else(|| root.to_string_lossy(), |name| name.to_string_lossy())
        .into_owned();
    read(git, name, root, true)
}

/// The Repository status of a worktree of a Project, called `name`. Like
/// [`read_root`], except that it does not look for a repository first: a
/// worktree's `.git` file was found when it was listed.
pub fn read_worktree(git: &Git, name: &str, dir: &Path) -> RepositoryStatus {
    read(git, name.to_string(), dir, false)
}

fn read(git: &Git, name: String, dir: &Path, check_repository: bool) -> RepositoryStatus {
    read_directory(git, &name, dir, check_repository)
        .unwrap_or_else(|reason| RepositoryStatus::unavailable(name, dir, format!("{reason:#}")))
}

/// The status of an available directory; the error is the reason it is
/// unavailable.
fn read_directory(
    git: &Git,
    name: &str,
    dir: &Path,
    check_repository: bool,
) -> Result<RepositoryStatus> {
    if !dir.exists() {
        bail!("directory {} does not exist", dir.display());
    }
    if check_repository && !project::has_repository(dir) {
        bail!("no git repository");
    }
    if !git.is_available() {
        bail!("git was not found on the PATH");
    }
    // One budget for every git command of the directory.
    let budget = git.read_budget();
    if !git.read_is_work_tree(dir, &budget)? {
        bail!("not a git working tree");
    }
    let report = parse_status(&git.read_status(dir, &budget)?);
    let operation = git.read_operation(dir, &budget)?;
    // An unborn `HEAD` has no commit to log nor to compare with the Default
    // branch.
    let (last_commit, default_branch) = if report.head.sha.is_some() {
        (
            Some(git.read_last_commit(dir, &budget)?),
            git.read_default_branch(dir, &budget)?,
        )
    } else {
        (None, None)
    };
    Ok(RepositoryStatus {
        name: name.to_string(),
        path: dir.to_string_lossy().into_owned(),
        state: RepositoryState::Available,
        reason: None,
        head: Some(report.head),
        upstream: report.upstream,
        default_branch,
        files: report.files,
        operation,
        last_commit,
    })
}

/// The Start points of a Project's `root` (milestone 6j, spec #328): the
/// Default branch first when there is one, always clean, then every local
/// branch by name, judged by `vibetrace_core::repository::start_point`.
/// Read from git as it is, never fetching, so "clean" is as of the last
/// fetch. Empty when `root` is gone, holds no git repository, `git` is not
/// on the `PATH` or `root` is not a git working tree; an error, with git's
/// message, when a git command fails or the budget of 5 s shared by all of
/// them runs out. Runs `git`: call it off the async runtime.
pub fn read_start_points(git: &Git, root: &Path) -> Result<Vec<StartPoint>> {
    if !root.exists() || !project::has_repository(root) || !git.is_available() {
        return Ok(Vec::new());
    }
    let budget = git.read_budget();
    if !git.read_is_work_tree(root, &budget)? {
        return Ok(Vec::new());
    }
    let mut points = Vec::new();
    if let Some(full) = git.default_branch_ref(root, &budget)?
        && let Some(commit) = git.read_ref_commit(root, &full, &budget)?
    {
        points.push(StartPoint {
            reference: full
                .strip_prefix("refs/remotes/")
                .unwrap_or(&full)
                .to_string(),
            commit,
            clean: true,
            reason: None,
        });
    }
    let mut branches = parse_local_branches(&git.read_local_branches(root, &budget)?);
    branches.sort_by(|a, b| a.name.cmp(&b.name));
    // One `status` per directory, read once even if several branches name it.
    let mut uncommitted: HashMap<String, bool> = HashMap::new();
    for branch in branches {
        let has_uncommitted = match &branch.worktree {
            Some(dir) if Path::new(dir).exists() => match uncommitted.get(dir) {
                Some(known) => *known,
                None => {
                    let report = parse_status(&git.read_status(Path::new(dir), &budget)?);
                    uncommitted.insert(dir.clone(), !report.files.is_empty());
                    !report.files.is_empty()
                }
            },
            _ => false,
        };
        points.push(start_point(&branch, has_uncommitted));
    }
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_that_is_gone_is_unavailable_with_its_name_and_path() {
        let temp = tempfile::tempdir().unwrap();
        let gone = temp.path().join("app-gone");

        let status = read_worktree(&Git::new(std::env::var_os("PATH")), "gone", &gone);

        assert_eq!(status.name, "gone");
        assert_eq!(status.path, gone.to_string_lossy());
        assert_eq!(status.state, RepositoryState::Unavailable);
        assert_eq!(
            status.reason,
            Some(format!("directory {} does not exist", gone.display()))
        );
        assert!(status.head.is_none() && status.files.is_empty());
    }
}
